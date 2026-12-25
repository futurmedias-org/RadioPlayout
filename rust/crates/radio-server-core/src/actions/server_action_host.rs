//! Porte de `Actions/ServerActionHost.cs`.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::{ActionContext, ActionFailure, ActionHost};
use radio_automation::playlist_edit_rules::{self, PlaylistEditContext, PlaylistEditVerdict};
use radio_automation::{EntryOrigin, EntryRef, EntryTiming, Playlist, PlaylistEntry, PlayoutMode};
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{DateTime, IncidentDto, InsertPosition, ItemKind, text};
use radio_server_data::{LogEntryRow, LogHourRow, LogList, MediaItem, RadioDb, VirtualFolder, hash_path, params};

use crate::error::{CoreError, Result};
use crate::grid_time::floor_hour;
use crate::playlist_store::PlaylistStore;
use crate::scheduling::DotnetRandom;
use crate::scheduling::scheduling_mapping::to_playlist_entry;
use crate::scheduling::screen_reservation::screen_integration::INTEGRATED_STATE;
use crate::station_playout_service::StationPlayoutService;
use crate::support::{file_stem, like};

/// Effets des actions cote serveur : playlist et automation de [`StationPlayoutService`], mediatheque en base. Positions : `Top` = premier element en attente (le
/// prochain a partir), `Next` = juste apres celui-ci, `End` = fin. Le cartwall n'existe pas sur le serveur : `TriggerCart` et `StopCarts` vont au journal.
pub struct ServerActionHost {
    service: Arc<StationPlayoutService>,
    db: RadioDb,
}

impl ServerActionHost {
    pub fn new(service: Arc<StationPlayoutService>, db: &RadioDb) -> Self {
        ServerActionHost { service, db: db.clone() }
    }

    fn playlist(&self) -> &Playlist {
        self.service.store().playlist()
    }

    /// Ligne a inserer, note « action » : extraits a venir, commande, fichier hors mediatheque, ou element de la mediatheque.
    async fn build_entry(
        &self,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
        origin: EntryOrigin,
    ) -> Result<PlaylistEntry> {
        let entry = self.source_entry(media_item_id, file_path).await?;
        Ok(PlaylistEntry {
            timing,
            fixed_time_utc,
            note: Some("action".to_owned()),
            origin,
            ..entry
        })
    }

    async fn source_entry(&self, media_item_id: Option<i64>, file_path: Option<&str>) -> Result<PlaylistEntry> {
        let path = file_path.filter(|p| !p.is_empty());
        if let (None, Some(path)) = (media_item_id, path) {
            // « Extraits à venir » (ADR-0029) : a rendre par l'automation au prechargement, jamais un fichier de la mediatheque.
            if let Some(count) = path.strip_prefix(PlaylistEntry::HOOK_SCHEME) {
                let count = text::parse_int(count).unwrap_or(PlaylistEntry::HOOK_COUNT);
                return Ok(PlaylistEntry::hook_placeholder(count, PlaylistEntry::HOOK_NOMINAL_MS, None));
            }
            // « Commande » (ADR-0030) : texte d'actions execute quand son tour vient, jamais un fichier.
            if let Some(command) = path.strip_prefix(PlaylistEntry::COMMAND_SCHEME) {
                return Ok(PlaylistEntry::command_entry(command, None));
            }
        }
        let mut db = self.db.context();
        let item = db
            .query::<MediaItem>()
            .filter("`StationId` = ?", params![self.service.station_id()]);
        let item = match (media_item_id, path) {
            (Some(id), _) => item.filter("`Id` = ?", params![id]).first().await?,
            (None, Some(path)) => item.filter("`FilePathHash` = ?", params![hash_path(path)]).first().await?,
            (None, None) => None,
        };
        match (item, path) {
            (Some(item), _) => available(&item),
            // Fichier hors mediatheque : insere tel quel (marqueurs par defaut), l'automation le decodera.
            (None, Some(path)) if PlaylistEntry::is_url_path(Some(path)) => {
                Ok(PlaylistEntry::stream_entry(path, None, PlaylistEntry::STREAM_MS))
            }
            (None, Some(path)) => Ok(PlaylistEntry {
                kind: ItemKind::Other,
                title: file_stem(path).to_owned(),
                file_path: path.to_owned(),
                ..PlaylistEntry::default()
            }),
            (None, None) => Err(unknown(media_item_id)),
        }
    }

    /// Element de la mediatheque insere a la main, note « médiathèque ».
    async fn media_entry(&self, media_item_id: i64) -> Result<PlaylistEntry> {
        let mut db = self.db.context();
        let item = db
            .query::<MediaItem>()
            .filter("`Id` = ? AND `StationId` = ?", params![media_item_id, self.service.station_id()]);
        let item = item.first().await?.ok_or_else(|| unknown(Some(media_item_id)))?;
        Ok(PlaylistEntry {
            note: Some("médiathèque".to_owned()),
            origin: EntryOrigin::Manual,
            ..available(&item)?
        })
    }

    /// Comme l'action InsertMedia, avec l'origine de la ligne : [`EntryOrigin::Manual`] pour une insertion depuis un poste, qui passe apres l'heure fixe si elle n'a pas
    /// eu le temps de partir avant (complement ADR-0011).
    pub async fn insert_media_as(
        &self,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
        origin: EntryOrigin,
    ) -> Result<()> {
        let entry = self.build_entry(media_item_id, file_path, timing, fixed_time_utc, origin).await?;
        self.insert_all(vec![entry], position);
        Ok(())
    }

    /// Insertion d'un operateur (commande Insert de la telecommande, complement ADR-0008 du 2026-11-15) : a l'index donne (element de la mediatheque) ou a la position,
    /// jugee et inseree sous le verrou de la playlist par [`playlist_edit_rules`] : jamais devant une ligne qui part, ni au milieu d'un ecran, ni juste devant une heure
    /// fixe imminente (l'index est recale apres). Les insertions des listes d'actions et de l'automation ne passent pas par ici. `context` est lu apres la lecture de
    /// l'element en base, juste avant l'insertion : l'etat de l'antenne juge est celui de l'instant ou la ligne entre.
    pub async fn insert_by_operator(
        &self,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        index: Option<i32>,
        position: InsertPosition,
        context: impl FnOnce() -> PlaylistEditContext,
    ) -> Result<PlaylistEditVerdict> {
        let index = index.filter(|_| media_item_id.is_some());
        let entry = match (index, media_item_id) {
            (Some(_), Some(media)) => self.media_entry(media).await?,
            _ => {
                self.build_entry(media_item_id, file_path, EntryTiming::Normal, None, EntryOrigin::Manual)
                    .await?
            }
        };
        let place = |list: &[EntryRef]| index.unwrap_or_else(|| i32::try_from(position_index(list, position)).unwrap_or(i32::MAX));
        let (verdict, _) = playlist_edit_rules::apply_insert(self.playlist(), entry, place, &context());
        Ok(verdict)
    }

    /// Candidats d'une source (categorie avec sous-categories et / ou dossier virtuel avec sous-arbre), les moins recemment diffuses d'abord, sans ceux deja en attente
    /// dans la playlist. Sans source : toute la mediatheque. Le secours et les bouche-trous ont leur propre tirage
    /// (`AirFillService`). `None` = dossier virtuel inconnu.
    async fn source_pool(&self, category_id: Option<i32>, virtual_folder_id: Option<i32>, size: i64) -> Result<Option<Vec<MediaItem>>> {
        let station = self.service.station_id();
        let mut db = self.db.context();
        // Categories secondaires comprises : la categorie tire aussi les titres qui y sont en secondaire.
        const OF_CATEGORY: &str = "EXISTS (SELECT 1 FROM `Categories` c WHERE c.`StationId` = ? AND (c.`Id` = ? OR c.`ParentId` = ?) \
             AND (c.`Id` = `MediaItems`.`CategoryId` OR EXISTS (SELECT 1 FROM `MediaItemCategories` s WHERE s.`MediaItemId` = `MediaItems`.`Id` \
             AND s.`CategoryId` = c.`Id`)))";
        let mut of_folder = (String::new(), params![]);
        if let Some(folder) = virtual_folder_id {
            let root = db
                .query::<VirtualFolder>()
                .filter("`Id` = ? AND `StationId` = ?", params![folder, station]);
            let Some(root) = root.first().await? else { return Ok(None) };
            let below = format!("{}/%", like::escape(root.path.trim_end_matches('/')));
            of_folder = (
                format!(
                    "EXISTS (SELECT 1 FROM `VirtualFolderItems` x JOIN `VirtualFolders` f ON f.`Id` = x.`VirtualFolderId` \
                     WHERE x.`MediaItemId` = `MediaItems`.`Id` AND f.`StationId` = ? AND (f.`Id` = ? OR f.`Path` LIKE ? {}))",
                    like::ESCAPE
                ),
                params![station, folder, below],
            );
        }
        // Les moins recemment diffuses d'abord, tirage dans une fenetre : meme esprit que la programmation, sans l'historique complet.
        let mut pool = db
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND NOT `IsMissing` AND `IsEnabled` AND `DuplicateOfId` IS NULL",
                params![station],
            )
            .filter_if(category_id.is_some(), OF_CATEGORY, params![station, category_id, category_id])
            .filter_if(virtual_folder_id.is_some(), &of_folder.0, of_folder.1)
            .order_by("`LastPlayedAt`, `Id`")
            .take(size)
            .to_list()
            .await?;
        let waiting = |list: &mut Vec<EntryRef>| -> HashSet<i64> {
            let id = |e: &PlaylistEntry| e.media_item_id.filter(|_| e.is_pending());
            list.iter().filter_map(|e| e.with(id)).collect()
        };
        let waiting = self.playlist().with(waiting);
        pool.retain(|m| !waiting.contains(&m.id));
        Ok(Some(pool))
    }

    async fn draw(
        &self,
        source: (Option<i32>, Option<i32>),
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed: Option<DateTime>,
    ) -> Result<i32> {
        let size = i64::from(count).saturating_mul(5).max(20);
        let Some(mut pool) = self.source_pool(source.0, source.1, size).await? else {
            return Ok(0);
        };
        let mut random = DotnetRandom::shared();
        let mut entries = Vec::new();
        while !pool.is_empty() && (entries.len() as i64) < i64::from(count) {
            let item = pool.remove(random.next(pool.len()));
            let first = entries.is_empty();
            let mut entry = PlaylistStore::from_media(&item, if first { timing } else { EntryTiming::Normal }, fixed.filter(|_| first));
            entry.note = Some("action".to_owned());
            entries.push(entry);
        }
        Ok(self.insert_all(entries, position).len() as i32)
    }

    async fn load_list(
        &self,
        name: &str,
        position: InsertPosition,
        timing: EntryTiming,
        fixed: Option<DateTime>,
        nominal: DateTime,
    ) -> Result<i32> {
        let station = self.service.station_id();
        let code = text::upper(name.trim());
        let hour_start = floor_hour(nominal);
        let hour_text = hour_start.naive().format("%H:%M");
        let mut db = self.db.context();
        let log_list = db
            .query::<LogList>()
            .filter("`StationId` = ? AND `Code` = ?", params![station, code.as_str()]);
        let Some(log_list) = log_list.first().await? else {
            let station = self.service.station_code();
            tracing::warn!("InsertList : liste {code} inconnue pour la station {station}");
            return Ok(0);
        };
        // Ecran integre a l'heure principale par un creneau Ecran (complement ADR-0011 du 2026-09-30) : ses lignes y sont deja (ou y seront au chargement de l'heure) ;
        // pas de seconde insertion, et ce n'est pas une erreur (l'action rend le nombre de lignes deja la).
        let integrated = db.query::<LogEntryRow>().filter(
            "`StationId` = ? AND `ScreenListId` = ? AND `LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `LogListId` = 0 AND `HourStartUtc` = ?)",
            params![station, log_list.id, hour_start],
        );
        let integrated = integrated.count().await?;
        if integrated > 0 {
            tracing::info!(
                "InsertList {code} : écran intégré à l'heure principale de {hour_text} UTC ({integrated} ligne(s)) : pas de seconde insertion"
            );
            return Ok(crate::support::count32(integrated));
        }
        let hour = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?",
                params![station, log_list.id, hour_start],
            )
            .tracked_first()
            .await?;
        // Etat 2 (integree) sans copie dans l'heure principale (etat incoherent) : l'ecran passe quand meme, par son evenement.
        let hour = hour.filter(|h| matches!(h.state, 0 | INTEGRATED_STATE));
        let mut rows = match &hour {
            Some(hour) => {
                db.query::<LogEntryRow>()
                    .filter("`LogHourId` = ?", params![hour.id])
                    .order_by("`Position`, `Id`")
                    .tracked_list()
                    .await?
            }
            None => Vec::new(),
        };
        let Some(mut hour) = hour.filter(|_| !rows.is_empty()) else {
            tracing::warn!("InsertList : liste {code} sans heure planifiee a {hour_text} UTC (ou deja inseree)");
            return Ok(0);
        };
        let entry = |(i, row): (usize, &radio_server_data::Tracked<LogEntryRow>)| PlaylistEntry {
            note: Some(code.clone()),
            screen: Some(log_list.name.clone()), // groupe au poste, comme un ecran integre
            timing: if i == 0 { timing } else { EntryTiming::Normal },
            fixed_time_utc: fixed.filter(|_| i == 0),
            ..to_playlist_entry(row)
        };
        let entries: Vec<_> = rows.iter().enumerate().map(entry).collect();
        // Base d'abord (pas de double insertion au prochain tir), playlist ensuite.
        hour.state = 1;
        for row in &mut rows {
            row.state = 1;
        }
        let mut save = db.save();
        save.update(&mut hour).update_range(&mut rows);
        save.commit().await?;
        // La playlist insere une copie numerotee : c'est son identifiant qui relie l'as-run a la liste d'origine (reporting publicitaire).
        let inserted = self.insert_all(entries, position);
        for (row, entry) in rows.iter_mut().zip(&inserted) {
            row.playlist_entry_id = Some(entry.id());
        }
        let mut save = db.save();
        save.update_range(&mut rows);
        if let Err(error) = save.commit().await {
            tracing::warn!("InsertList : identifiants de playlist non enregistres pour {code} {hour_text} : {error}");
        }
        tracing::info!("InsertList {code} : {} ligne(s) inseree(s) pour {hour_text} UTC", inserted.len());
        Ok(inserted.len() as i32)
    }

    /// Insere des lignes qui se suivent, en une seule modification. En C#, l'index etait lu avant l'insertion, sans verrou entre les deux.
    fn insert_all(&self, entries: Vec<PlaylistEntry>, position: InsertPosition) -> Vec<EntryRef> {
        let playlist = self.playlist();
        let numbered = |entry| {
            EntryRef::new(PlaylistEntry {
                id: playlist.new_id(),
                ..entry
            })
        };
        let entries: Vec<EntryRef> = entries.into_iter().map(numbered).collect();
        if !entries.is_empty() {
            playlist.mutate(|list| {
                let at = position_index(list, position);
                list.splice(at..at, entries.iter().cloned());
            });
        }
        entries
    }
}

/// Index des positions d'insertion : `Top` = premier element en attente, `Next` = juste apres lui, `End` = fin.
fn position_index(list: &[EntryRef], position: InsertPosition) -> usize {
    let first = list.iter().position(|e| e.with(PlaylistEntry::is_pending));
    match (first, position) {
        (Some(first), InsertPosition::Top) => first,
        (Some(first), InsertPosition::Next | InsertPosition::Unknown(_)) => first + 1,
        _ => list.len(),
    }
}

fn available(item: &MediaItem) -> Result<PlaylistEntry> {
    if item.is_missing {
        return Err(CoreError::invalid(format!("fichier manquant : {}", item.file_path)));
    }
    Ok(PlaylistStore::from_media(item, EntryTiming::Normal, None))
}

fn unknown(media_item_id: Option<i64>) -> CoreError {
    let id = media_item_id.map(|id| id.to_string()).unwrap_or_default();
    CoreError::invalid(format!("élément #{id} introuvable dans la médiathèque de la station"))
}

#[async_trait]
impl ActionHost for ServerActionHost {
    async fn insert_media(
        &self,
        _run: &ActionContext,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> std::result::Result<(), ActionFailure> {
        let insert = self.insert_media_as(media_item_id, file_path, position, timing, fixed_time_utc, EntryOrigin::Other);
        Ok(insert.await?)
    }

    /// Insertion a la main a un index, sans les gardes du direct. La telecommande passe par [`insert_by_operator`](Self::insert_by_operator) ; gardee pour
    /// l'interface partagee avec le poste.
    async fn insert_media_at(&self, _run: &ActionContext, media_item_id: i64, index: i32) -> std::result::Result<(), ActionFailure> {
        let entry = self.media_entry(media_item_id).await?;
        self.playlist().insert_at(entry, |list| {
            // Jamais avant la premiere ligne en attente : ce qui est passe ou a l'antenne ne bouge pas.
            let first = position_index(list, InsertPosition::Top);
            Some(usize::try_from(index).unwrap_or(0).clamp(first, list.len()))
        });
        Ok(())
    }

    async fn insert_from_source(
        &self,
        _run: &ActionContext,
        category_id: Option<i32>,
        virtual_folder_id: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> std::result::Result<i32, ActionFailure> {
        let source = (category_id, virtual_folder_id);
        Ok(self.draw(source, count, position, timing, fixed_time_utc).await?)
    }

    /// Insere la liste de log separee `list` (code, ex. ECRAN15) pour l'heure de l'evenement : les lignes planifiees passent en playlist dans l'ordre, la premiere avec le
    /// timing demande. L'heure est marquee chargee et chaque ligne garde l'identifiant de playlist : l'as-run remonte a la liste d'origine (reporting publicitaire).
    async fn insert_list(
        &self,
        run: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> std::result::Result<i32, ActionFailure> {
        Ok(self.load_list(list, position, timing, fixed_time_utc, run.nominal_utc).await?)
    }

    async fn play_next(&self, _run: &ActionContext) -> std::result::Result<(), ActionFailure> {
        self.service.engine().play_next();
        Ok(())
    }

    async fn fade(&self, _run: &ActionContext, fade: Option<TimeSpan>) -> std::result::Result<(), ActionFailure> {
        self.service.engine().fade_current(fade);
        Ok(())
    }

    async fn stop(&self, _run: &ActionContext, fade: bool) -> std::result::Result<(), ActionFailure> {
        match fade {
            true => self.service.engine().fade_current(Some(TimeSpan::from_secs(1))),
            false => self.service.engine().stop_all(),
        }
        Ok(())
    }

    async fn skip_next(&self, _run: &ActionContext) -> std::result::Result<(), ActionFailure> {
        self.service.engine().skip_next();
        Ok(())
    }

    async fn resume(&self, _run: &ActionContext) -> std::result::Result<(), ActionFailure> {
        self.service.engine().resume_at_current_time(None, false);
        Ok(())
    }

    async fn set_mode(&self, _run: &ActionContext, mode: PlayoutMode) -> std::result::Result<(), ActionFailure> {
        self.service.engine().set_mode(mode);
        Ok(())
    }

    async fn trigger_cart(&self, _run: &ActionContext, page: Option<&str>, index: i32) -> std::result::Result<(), ActionFailure> {
        let page = page.unwrap_or_default();
        tracing::info!("TriggerCart {page}/{index} ignore : pas de cartwall sur le serveur (action de studio)");
        Ok(())
    }

    async fn stop_carts(&self, _run: &ActionContext, _fade: bool) -> std::result::Result<(), ActionFailure> {
        tracing::info!("StopCarts ignore : pas de cartwall sur le serveur (action de studio)");
        Ok(())
    }

    async fn log(&self, _run: &ActionContext, level: &str, message: &str) -> std::result::Result<(), ActionFailure> {
        let is = |names: &[&str]| names.iter().any(|n| eq_ignore_case(n, level));
        if is(&["error", "erreur"]) {
            tracing::error!("Action Log : {message}");
        } else if is(&["warning", "warn", "alerte"]) {
            tracing::warn!("Action Log : {message}");
        } else {
            tracing::info!("Action Log : {message}");
            return Ok(());
        }
        self.service.raise_incident(IncidentDto {
            at_utc: DateTime::utc_now(),
            kind: "action".to_owned(),
            message: message.to_owned(),
            entry_id: None,
            source: "server".to_owned(),
        });
        Ok(())
    }
}
