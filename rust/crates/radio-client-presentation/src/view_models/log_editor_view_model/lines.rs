//! Gestes sur une ligne, insertion depuis la mediatheque, import et export d'une heure.

use std::{
    path::Path,
    rc::{Rc, Weak},
};

use radio_client_core::{Error, Result};
use radio_contracts::{ItemKind, LogEntryDto, LogHourDto, text};

use super::{Entry, LogEditorViewModel, LogEntryViewModel, plural};
use crate::{
    abstractions::{Answer, blocking},
    services::ConfirmRequest,
    view_models::{MediaInsertTarget, time_text},
};

const BUSY: &str = "modification en cours, réessayez dans un instant";

/// « Heure choisie » pour le navigateur : apres la ligne choisie, sinon en fin d'heure.
pub(super) struct HourTarget(pub Weak<LogEditorViewModel>);

impl MediaInsertTarget for HourTarget {
    /// « heure 12:00 · après la ligne 5 », « heure 12:00 · en fin d'heure ».
    fn label(&self) -> String {
        let vm = self.0.upgrade();
        let Some((vm, hour)) = vm.and_then(|vm| vm.selected_hour.get().map(|hour| (vm, hour))) else {
            return "heure choisie".to_owned();
        };
        match vm.selected_entry.get() {
            Some(entry) => format!("heure {} · après la ligne {}", hour.label, entry.position() + 1),
            None => format!("heure {} · en fin d'heure", hour.label),
        }
    }

    fn can_insert(&self) -> bool {
        let suits = |vm: Rc<LogEditorViewModel>| !vm.is_busy.get() && vm.selected_hour.get().is_some_and(|h| h.is_log_editable());
        self.0.upgrade().is_some_and(suits)
    }

    fn insert(&self, media_item_id: i64, at_end: bool) -> Answer<Option<String>> {
        let vm = self.0.upgrade();
        Box::pin(async move { vm?.insert_media(media_item_id, at_end).await })
    }
}

impl LogEditorViewModel {
    pub fn hour_insert_target(&self) -> Rc<dyn MediaInsertTarget> {
        self.hour_target.clone()
    }

    /// Insere un element de la mediatheque dans l'heure choisie. Rend le refus, `None` si l'element est entre.
    pub async fn insert_media(&self, media_item_id: i64, at_end: bool) -> Option<String> {
        let Some(hour) = self.selected_hour.get().filter(|h| h.is_log_editable()) else {
            let refusal = if self.store.edits_loaded_hours() {
                "Choisissez une heure à venir dans la colonne des heures"
            } else {
                "Choisissez une heure planifiée (non chargée) dans la colonne des heures"
            };
            return Some(refusal.to_owned());
        };
        if self.is_busy.get() {
            return Some(BUSY.to_owned());
        }
        let after = self.selected_entry.get().filter(|_| !at_end);
        let position = after.map_or(i32::MAX, |e| e.position() + 1);
        let (at, list) = (hour.hour_start_utc, self.list_id());
        let mut refusal = None;
        self.run(async {
            let dto = self
                .call(move |store, station| async move { store.insert_entry_in(station, at, position, media_item_id, list).await })
                .await;
            match dto {
                Ok(dto) => {
                    let count = dto.entries.len();
                    self.apply_hour(dto, None);
                    self.set_status(format!("Élément ajouté à l'heure {} ({count} éléments)", hour.label), false);
                }
                Err(error) => {
                    self.set_status(format!("Insertion : {error}"), true);
                    refusal = Some(error.to_string());
                }
            }
            Ok(())
        })
        .await;
        refusal
    }

    // ------------------------------------------------------------------ une ligne

    /// Pourquoi une ligne d'une heure chargee ne se modifie plus dans le LOG (contrat 1.35), quand le LOG suffit a le dire. Le reste (deja passee, a l'antenne,
    /// preparee) depend de la playlist : le serveur le refuse en disant pourquoi.
    pub fn loaded_line_block(&self, entry: Option<&LogEntryViewModel>) -> Option<&'static str> {
        let entry = entry?;
        entry.hour().filter(|h| h.is_loaded() && h.loaded_editable.get())?;
        if entry.dto.state == 3 {
            Some("Ligne non passée à l'antenne (sautée ou trop tardive) : elle ne se modifie plus.")
        } else if entry.dto.kind == ItemKind::Voicetrack || entry.has_overlay() {
            Some("Heure déjà chargée : les voix de son LOG ne se modifient plus. Retouchez-les dans la playlist d'antenne.")
        } else {
            None
        }
    }

    /// La raison pour la ligne choisie ; vide sinon.
    pub fn selected_entry_block(&self) -> &'static str {
        self.loaded_line_block(self.selected_entry.get().as_deref()).unwrap_or_default()
    }

    /// Une ligne d'ecran se modifie dans la liste de l'ecran ; plusieurs lignes choisies se retirent seulement.
    pub(super) fn can_edit_entry(&self) -> bool {
        let Some(entry) = self.selected_entry.get().filter(|e| !e.is_in_screen()) else {
            return false;
        };
        !self.is_busy.get()
            && self.selected_hour.get().is_some_and(|h| h.is_log_editable())
            && self.loaded_line_block(Some(&entry)).is_none()
            && !self.has_multi_selection()
    }

    /// Un ecran choisi (en-tete ou ligne d'ecran) bouge en entier.
    pub(super) fn can_move(&self, delta: i32) -> bool {
        if self.is_screen_selection() {
            return !self.has_multi_selection() && self.can_move_screen(delta);
        }
        let last = self.entries.len().saturating_sub(1);
        let at = self
            .selected_entry
            .get()
            .and_then(|e| usize::try_from(e.position()).ok())
            .unwrap_or_default();
        self.can_edit_entry() && if delta < 0 { at > 0 } else { at < last }
    }

    pub(super) async fn replace_selected(&self) {
        let Some(entry) = self.selected_entry.get() else { return };
        let (id, position) = (entry.id(), entry.position());
        self.run(async {
            let hour = self
                .call(move |store, station| async move { store.replace_entry(station, id).await })
                .await?;
            let fresh = hour.entries.iter().find(|e| e.position == position).cloned();
            self.apply_hour(hour, fresh.as_ref().map(|e| e.id));
            let status = fresh.map_or("Remplacé".to_owned(), |e| {
                let note = e.note.filter(|n| n.contains(':')).map(|n| format!(" ({n})"));
                format!(
                    "Remplacé par {}{}",
                    time_text::item_label(&e.artist, &e.title),
                    note.unwrap_or_default()
                )
            });
            self.set_status(status, false);
            Ok(())
        })
        .await;
    }

    pub(super) async fn remove_selected(&self) {
        if self.has_multi_selection() {
            return self.remove_marked().await;
        }
        if self.is_screen_selection() {
            return self.remove_screen_selection().await;
        }
        let Some(entry) = self.selected_entry.get() else { return };
        let hour_label = self.selected_hour.get().map(|h| h.label.clone()).unwrap_or_default();
        let question = ConfirmRequest::destructive(
            format!("Retirer {} de l'heure {hour_label} ?", entry.quoted()),
            "La ligne quitte le log ; les lignes suivantes avancent d'autant.",
            "Retirer",
        );
        if !self.dialogs.confirm(question).await {
            return;
        }
        let id = entry.id();
        self.run(async {
            let hour = self
                .call(move |store, station| async move { store.remove_entry(station, id).await })
                .await?;
            let next = line_at(&hour, entry.position()).map(|e| e.id);
            self.apply_hour(hour, next);
            self.set_status(format!("Retiré : {}", entry.label()), false);
            Ok(())
        })
        .await;
    }

    /// Memes regles que Monter / Descendre.
    pub fn can_drag_entry(&self, entry: Option<&LogEntryViewModel>) -> bool {
        let suits = |e: &LogEntryViewModel| !e.is_in_screen() && e.hour().is_some_and(|h| h.is_log_editable());
        !self.is_busy.get() && entry.is_some_and(suits) && !self.has_multi_selection() && self.loaded_line_block(entry).is_none()
    }

    /// Deplace une ligne dans son heure (glisser-deposer).
    pub async fn move_entry_to(&self, entry: &LogEntryViewModel, position: i32) {
        if self.can_drag_entry(Some(entry)) {
            self.move_line(entry.id(), position).await;
        }
    }

    /// Un ecran se saute en entier.
    pub(super) async fn move_by(&self, delta: i32) {
        if self.is_screen_selection() {
            return self.move_screen(delta).await;
        }
        if let Some(entry) = self.selected_entry.get() {
            self.move_line(entry.id(), super::screens::line_step(&entry, delta)).await;
        }
    }

    /// Le statut dit la position ou la ligne est vraiment, lue dans la reponse.
    async fn move_line(&self, id: i64, position: i32) {
        self.run(async {
            let hour = self
                .call(move |store, station| async move { store.move_entry(station, id, position).await })
                .await?;
            let real = hour.entries.iter().find(|e| e.id == id).map_or(position, |e| e.position);
            self.apply_hour(hour, Some(id));
            self.set_status(format!("Déplacé en position {}", real + 1), false);
            Ok(())
        })
        .await;
    }

    // ------------------------------------------------------------------ fichiers

    pub(super) fn can_export(&self) -> bool {
        !self.is_busy.get() && self.selected_hour.get().is_some_and(|h| h.is_generated())
    }

    /// Exporte l'heure choisie : « xml » (reimportable) ou « m3u ».
    pub(super) async fn export_hour(&self, format: Option<&str>) {
        let Some(hour) = self.selected_hour.get() else { return };
        let is_m3u = format.is_some_and(|format| format.eq_ignore_ascii_case("m3u"));
        let (format, filter) = if is_m3u {
            ("m3u", "Liste M3U|*.m3u")
        } else {
            ("xml", "Log XML Radio|*.xml")
        };
        let at = hour.hour_start_utc;
        let stamp = at.in_zone(self.zone).naive().format("%Y%m%d-%H");
        let suggested = format!("log-{}-{stamp}h.{format}", self.station_label).replace(' ', "_");
        let Some(path) = self.dialogs.save_file(filter, &suggested).await else {
            return;
        };
        self.run(async {
            let list = self.list_id();
            let body = self
                .call(move |store, station| async move { store.export_hour(station, at, format, list).await })
                .await?;
            let file = path.clone();
            on_disk(move || std::fs::write(file, body)).await?;
            let status = format!("Heure {} exportée ({}) : {path}", hour.label, text::upper(format));
            self.set_status(status, false);
            Ok(())
        })
        .await;
    }

    pub(super) fn can_import(&self) -> bool {
        !self.is_busy.get() && self.selected_hour.get().is_some_and(|h| !h.is_loaded())
    }

    /// Remplace le contenu de l'heure choisie par un fichier XML Radio ou M3U.
    pub(super) async fn import_hour(&self) {
        let Some(hour) = self.selected_hour.get() else { return };
        let filter = "Log XML Radio ou M3U|*.xml;*.m3u|Tous les fichiers|*.*";
        let Some(path) = self.dialogs.pick_file(filter, None).await else {
            return;
        };
        if hour.is_generated() {
            let name = Path::new(&path)
                .file_name()
                .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
            let question = ConfirmRequest::destructive(
                format!("Remplacer l'heure {} par le fichier ?", hour.label),
                format!("Les {} de l'heure sont remplacés par ceux de « {name} ».", hour.count_text()),
                "Remplacer l'heure",
            );
            if !self.dialogs.confirm(question).await {
                return;
            }
        }
        self.run(async {
            let list = self.list_id();
            let at = hour.hour_start_utc;
            let content = on_disk(move || std::fs::read(path)).await?;
            let content = decode(&content);
            let dto = self
                .call(move |store, station| async move { store.import_hour(station, at, &content, list).await })
                .await?;
            let count = dto.entries.len();
            self.apply_hour(dto, None);
            self.set_status(format!("Heure {} importée : {count} élément{}", hour.label, plural(count)), false);
            Ok(())
        })
        .await;
    }

    pub(super) fn line_of_day(&self, id: i64) -> Option<Entry> {
        self.day_entries.with(|lines| lines.iter().find(|e| e.id() == id).cloned())
    }
}

/// Ligne a la place `position` d'une heure, ou la derniere.
pub(super) fn line_at(hour: &LogHourDto, position: i32) -> Option<&LogEntryDto> {
    let last = crate::support::count(hour.entries.len().saturating_sub(1));
    hour.entries.iter().find(|e| e.position == position.min(last))
}

async fn on_disk<T: Send + 'static>(work: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> Result<T> {
    match blocking(work).await {
        Some(done) => done.map_err(Error::from),
        None => Err(Error::InvalidOperation("Opération annulée.".to_owned())),
    }
}

/// Comme `File.ReadAllText` : la marque d'ordre des octets dit l'encodage, UTF-8 sinon.
fn decode(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks().0.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, text @ ..] => String::from_utf8_lossy(text).into_owned(),
        [0xFF, 0xFE, text @ ..] => utf16(text, u16::from_le_bytes),
        [0xFE, 0xFF, text @ ..] => utf16(text, u16::from_be_bytes),
        text => String::from_utf8_lossy(text).into_owned(),
    }
}
