//! Station des tests de l'heure libre (`FreeHourStation`).
#![allow(dead_code)]

use std::sync::Arc;

use radio_automation::{DateTimeSpans as _, EntryStatus, Playlist};
use radio_contracts::{DateTime, ItemKind};
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_core::scheduling::{LogLoader, SchedulingService};
use radio_server_data::{Category, LogEntryRow, LogHourRow, MediaItem, RadioDb, RadioDbContext, Station, hash_path, params};

use super::support::MemoryStore;
use crate::common::TestDatabase;

/// Titre de cloture apres l'emission (facultatif) : la ligne qu'un operateur peut retirer pour finir plus tot.
pub const CLOSING_TITLE: &str = "Titre de clôture";

/// Titre de l'emission longue de l'heure faite a la main.
pub const SHOW_TITLE: &str = "Émission en public";

/// Depart de l'emission dans l'heure faite a la main : top 8 s, promo 30 s, titre 177 s, promo 30 s.
pub const SHOW_OFFSET_MS: i64 = 245_000;

/// Fuseau de Paris, musique (titres de 3 a 4 minutes, segue 4 s avant la fin, fichiers synthetiques « sim:<ms>/<nom> » du rejeu d'antenne) et trois jingles de 8 s. Le
/// cas reel : une heure faite a la main (top, promo, titre, promo, puis une emission longue partie a +04:05), importee comme un fichier XML.
pub struct FreeHourStation {
    base: TestDatabase,
    pub station_id: i32,
    pub music: i32,
    pub ads: i32,
    /// Jingle de 8 s qui sert de top a l'heure faite a la main.
    pub top_id: i64,
}

fn media(station_id: i32, category_id: i32, kind: ItemKind, path: String, title: String, artist: &str, ms: i32) -> MediaItem {
    MediaItem {
        station_id,
        category_id: Some(category_id),
        kind,
        file_path_hash: hash_path(&path),
        file_path: path,
        title,
        artist: artist.into(),
        duration_ms: ms,
        search_text: "x".into(),
        ..Default::default()
    }
}

impl FreeHourStation {
    pub async fn new() -> Self {
        Self::with_library(400, 60, 8000).await
    }

    /// `titles` titres repartis sur `artists` artistes, jingles de `jingle_ms`.
    pub async fn with_library(titles: i32, artists: i32, jingle_ms: i32) -> Self {
        let base = TestDatabase::new().await;
        let mut db = base.db.context();
        let mut station = Station {
            code: "RADIO".into(),
            name: "Ma radio".into(),
            time_zone: "Europe/Paris".into(),
            ..Default::default()
        };
        db.add(&mut station).await.unwrap();
        let station_id = station.id;
        let mut categories = [
            ("MUS", "Musique", ItemKind::Music),
            ("JIN", "Jingles", ItemKind::Jingle),
            ("PUB", "Publicité", ItemKind::Ad),
        ]
        .map(|(code, name, kind)| Category {
            station_id,
            code: code.into(),
            name: name.into(),
            kind,
            ..Default::default()
        });
        db.add_range(&mut categories).await.unwrap();
        let [music, jingles, ads] = categories.map(|c| c.id);
        let mut items: Vec<MediaItem> = (0..titles)
            .map(|i| {
                let ms = (180 + (i * 7) % 61) * 1000;
                MediaItem {
                    album: Some(format!("Album {}", i / 12)),
                    energy: Some(1 + i % 10),
                    auto_cue_out_ms: Some(ms),
                    auto_segue_ms: Some(ms - 4000),
                    ..media(
                        station_id,
                        music,
                        ItemKind::Music,
                        format!("sim:{ms}/m{i:04}"),
                        format!("Titre {i:04}"),
                        &format!("Artiste {:03}", i % artists),
                        ms,
                    )
                }
            })
            .collect();
        items.extend((0..3).map(|j| {
            media(
                station_id,
                jingles,
                ItemKind::Jingle,
                format!("sim:{jingle_ms}/j{j}"),
                format!("Jingle {j}"),
                "",
                jingle_ms,
            )
        }));
        items.extend((0..4).map(|a| {
            media(
                station_id,
                ads,
                ItemKind::Ad,
                format!("sim:30000/a{a}"),
                format!("Spot {a}"),
                "Annonceur",
                30_000,
            )
        }));
        db.add_range(&mut items).await.unwrap();
        drop(db);
        FreeHourStation {
            base,
            station_id,
            music,
            ads,
            top_id: items[titles as usize].id,
        }
    }

    pub fn db(&self) -> &RadioDb {
        &self.base.db
    }

    pub fn context(&self) -> RadioDbContext {
        self.base.db.context()
    }

    pub fn service(&self) -> SchedulingService {
        SchedulingService::new(self.base.db.clone())
    }

    /// Chargeur avec sa programmation, comme sur le serveur.
    pub fn loader(&self) -> LogLoader {
        LogLoader::new(self.base.db.clone()).with_scheduling(self.service())
    }

    pub fn store(&self) -> Arc<MemoryStore> {
        Arc::new(MemoryStore::new(self.station_id, &self.base.db))
    }

    /// L'heure du cas reel, en XML Radio : top (jingle de 8 s, heure fixe au debut de l'heure), promo, titre, promo, puis l'emission de `show_ms` (59:15 dans le cas reel :
    /// fin a +63:20). `extra_hard_at_ms` : une heure fixe interne posee sur le titre (une heure importee qui en porte), pour verifier qu'une heure libre la retire.
    pub fn show_hour_xml(&self, show_ms: i64, extra_hard_at_ms: Option<i32>, closing_ms: Option<i64>) -> String {
        let entry = |kind: &str, title: &str, path: &str, ms: i64, more: &str| {
            format!("<Entry kind=\"{kind}\" title=\"{title}\" artist=\"\" filePath=\"{path}\" durationMs=\"{ms}\" {more} />")
        };
        let hard = |offset: i32| format!("timing=\"Hard\" offsetMs=\"{offset}\"");
        let normal = "timing=\"Normal\"";
        let mut xml = "<LogHour version=\"1\">".to_owned();
        let top = format!("{} mediaItemId=\"{}\"", hard(0), self.top_id);
        xml += &entry("Jingle", "Jingle 0", "sim:8000/j0", 8000, &top);
        xml += &entry("Jingle", "Promo du soir", "sim:30000/promo1", 30_000, normal);
        let opening = extra_hard_at_ms.map_or_else(|| normal.to_owned(), hard);
        xml += &entry("Music", "Titre d'ouverture", "sim:177000/ouverture", 177_000, &opening);
        xml += &entry("Jingle", "Promo de l'émission", "sim:30000/promo2", 30_000, normal);
        xml += &entry("Other", SHOW_TITLE, &format!("sim:{show_ms}/emission"), show_ms, normal);
        if let Some(ms) = closing_ms {
            xml += &entry("Music", CLOSING_TITLE, &format!("sim:{ms}/cloture"), ms, normal);
        }
        xml + "</LogHour>"
    }

    /// Lignes de log d'une heure de la liste principale, dans l'ordre.
    pub async fn rows(&self, hour: DateTime) -> Vec<LogEntryRow> {
        let filter = "`LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?)";
        let mut db = self.context();
        let rows = db.query::<LogEntryRow>().filter(filter, params![self.station_id, hour]);
        rows.order_by("`Position`").to_list().await.unwrap()
    }

    /// Etat d'une heure de la liste principale.
    pub async fn hour_state(&self, hour: DateTime) -> i32 {
        self.hour_row(hour).await.state
    }

    /// L'heure de la liste principale, sans ses lignes.
    pub async fn hour_row(&self, hour: DateTime) -> LogHourRow {
        let mut db = self.context();
        let row = db.query::<LogHourRow>().filter(
            "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?",
            params![self.station_id, hour],
        );
        row.first().await.unwrap().expect("heure de log presente")
    }
}

/// Etat de la playlist pendant l'emission de l'heure `hour`, comme le moteur le laisse : tout ce qui la precede joue, l'emission a l'antenne depuis `started_utc` (ancre
/// comprise). Pour les tests du chargeur sans rejeu d'antenne.
pub fn show_on_air(store: &MemoryStore, hour: DateTime, started_utc: DateTime) {
    let playlist: &Playlist = store.playlist();
    playlist.mutate(|list| {
        for e in list.iter() {
            let stop = e.update(|e| {
                if e.log_hour_utc == Some(hour) && e.title == SHOW_TITLE {
                    e.status = EntryStatus::Playing;
                    e.started_at_utc = Some(started_utc);
                    e.air_anchor_utc = Some(started_utc);
                    return true;
                }
                if !e.is_done() {
                    e.status = EntryStatus::Played;
                    let started = *e.started_at_utc.get_or_insert(e.scheduled_at_utc.unwrap_or(hour));
                    e.ended_at_utc = Some(started.plus(e.air_length()));
                }
                false
            });
            if stop {
                break;
            }
        }
    });
}
