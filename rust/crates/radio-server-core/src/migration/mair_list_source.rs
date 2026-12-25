//! Porte de `Migration/MairListSource.cs`.

use std::collections::VecDeque;

use chrono::TimeDelta;
use futures_util::stream;
use radio_contracts::DateTime;
use radio_server_data::{DbError, DbProvider, FromRow, RadioDb, RadioDbContext, ReadOnlyCommandGuard, params};
use radio_server_encoders::BoxFuture;

use super::mair_list_model::PlayLogStream;
use super::{
    MairListSnapshot, MairListSource, MlAssignment, MlAttribute, MlCampaign, MlCampaignEntry, MlConfig, MlCue, MlFolder, MlFolderConfig,
    MlItem, MlItemFolder, MlPlayLog, MlRestriction, MlStorage, MlSubplaylist, MlTemplate,
};
use crate::error::Result;

/// Elements lus par requete : une commande est limitee a 60 s, et le XML des elements pese.
const ITEMS_PER_QUERY: i64 = 5000;
/// Tranche d'as-run lue d'un coup.
const LOG_SPAN: TimeDelta = TimeDelta::days(31);

/// Lecture de la base mAirList (MariaDB / MySQL) : requetes simples, aucune ecriture. La chaine de connexion designe la base source (ex. mairlist_src).
pub struct MySqlMairListSource {
    db: RadioDb,
}

type PlayLogRow = (
    DateTime,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<f64>,
    Option<i64>,
    Option<i64>,
);

/// Un texte, meme range dans une colonne binaire ; `NULL` se lit vide.
fn text(column: &str) -> String {
    format!("COALESCE(CONVERT({column} USING utf8mb4), '')")
}

fn text_or_null(column: &str) -> String {
    format!("CONVERT({column} USING utf8mb4)")
}

fn int(column: &str) -> String {
    format!("CAST({column} AS SIGNED)")
}

fn double(column: &str) -> String {
    format!("({column} + 0E0)")
}

fn date(column: &str) -> String {
    format!("CAST({column} AS DATETIME(6))")
}

async fn read<R: FromRow>(db: &mut RadioDbContext, columns: &[String], from: &str) -> std::result::Result<Vec<R>, DbError> {
    db.rows(&format!("SELECT {} FROM {from}", columns.join(", ")), &params![]).await
}

impl MySqlMairListSource {
    pub fn new(connection_string: &str) -> std::result::Result<Self, DbError> {
        let db = RadioDb::read_only(DbProvider::MariaDb, connection_string, ReadOnlyCommandGuard::default())?;
        Ok(MySqlMairListSource { db })
    }

    async fn load_items(&self, db: &mut RadioDbContext) -> std::result::Result<Vec<MlItem>, DbError> {
        type Row = (
            i64,
            String,
            String,
            String,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<DateTime>,
        );
        let columns = [
            int("idx"),
            text("title"),
            text("artist"),
            text("type"),
            double("duration"),
            double("totalduration"),
            double("amplification"),
            text_or_null("comment"),
            int("storage"),
            text_or_null("filename"),
            text_or_null("xmldata"),
            date("created"),
        ];
        let mut items: Vec<MlItem> = Vec::new();
        loop {
            let after = items.last().map(|i| format!("WHERE idx > {}", i.idx)).unwrap_or_default();
            let from = format!("items {after} ORDER BY idx LIMIT {ITEMS_PER_QUERY}");
            let page: Vec<Row> = read(db, &columns, &from).await?;
            let last = (page.len() as i64) < ITEMS_PER_QUERY;
            items.extend(page.into_iter().map(|r| MlItem {
                idx: r.0,
                title: r.1,
                artist: r.2,
                kind: r.3,
                duration: r.4,
                total_duration: r.5,
                amplification: r.6,
                comment: r.7,
                storage: r.8,
                filename: r.9,
                xml_data: r.10,
                created: r.11,
            }));
            if last {
                return Ok(items);
            }
        }
    }

    async fn load_all(&self) -> std::result::Result<MairListSnapshot, DbError> {
        let db = &mut self.db.context();
        let named = |table| ([int("idx"), text("name"), text("xmldata")], table);
        let templates = |rows: Vec<(i64, String, String)>| rows.into_iter().map(|(idx, name, xml)| MlTemplate { idx, name, xml }).collect();
        let assigned = [
            int("subplaylist"),
            text("`condition`"),
            int("weekday"),
            int("hour"),
            int("template"),
        ];
        let assignments = |rows: Vec<(i64, String, i32, i32, i64)>| {
            let assignment = |(subplaylist, condition, weekday, hour, template)| MlAssignment {
                subplaylist,
                condition,
                weekday,
                hour,
                template,
            };
            rows.into_iter().map(assignment).collect()
        };

        let folders: Vec<(i64, Option<i64>, String)> = read(db, &[int("idx"), int("parent"), text("name")], "folders").await?;
        let storages: Vec<(i64, String, String)> = read(db, &[int("idx"), text("name"), text("defaultLocation")], "storages").await?;
        let items = self.load_items(db).await?;
        let item_folders: Vec<(i64, i64)> = read(db, &[int("item"), int("folder")], "item_folders").await?;
        let cues: Vec<(i64, String, f64)> = read(
            db,
            &[int("item"), text("type"), double("value")],
            "item_cuemarkers WHERE value IS NOT NULL",
        )
        .await?;
        let attributes: Vec<(i64, String, String)> = read(
            db,
            &[int("item"), text("name"), text("value")],
            "item_attributes WHERE value IS NOT NULL",
        )
        .await?;
        let restrictions: Vec<(i64, String, Option<DateTime>, Option<DateTime>)> = read(
            db,
            &[int("item"), text("hours"), date("not_before"), date("not_after")],
            "item_restrictions",
        )
        .await?;
        let config: Vec<(String, String)> = read(db, &[text("name"), text("value")], "config").await?;
        let folder_config: Vec<(i64, String, String)> = read(db, &[int("folder"), text("name"), text("value")], "folder_config").await?;
        let subplaylists: Vec<(i64, String, Option<i32>)> =
            read(db, &[int("idx"), text("name"), int("target_duration")], "subplaylists").await?;
        let (columns, table) = named("templates");
        let hour_templates = templates(read(db, &columns, table).await?);
        let (columns, table) = named("musictemplates");
        let music_templates = templates(read(db, &columns, table).await?);
        let template_assignments = assignments(read(db, &assigned, "template_assignment").await?);
        let music_template_assignments = assignments(read(db, &assigned, "musictemplate_assignment").await?);
        type CampaignRow = (
            i64,
            i64,
            Option<String>,
            Option<i32>,
            Option<DateTime>,
            Option<DateTime>,
            Option<i64>,
        );
        let columns = [
            int("item"),
            int("campaign"),
            text_or_null("description"),
            int("priority"),
            date("not_before"),
            date("not_after"),
            int("enabled"),
        ];
        let campaigns: Vec<CampaignRow> = read(db, &columns, "item_campaigns").await?;
        let columns = ["item", "campaign", "weekday", "hour", "block"].map(int);
        let campaign_entries: Vec<(i64, i64, i32, i32, i32)> = read(db, &columns, "item_campaign_entries").await?;

        Ok(MairListSnapshot {
            folders: folders
                .into_iter()
                .map(|(idx, parent, name)| MlFolder { idx, parent, name })
                .collect(),
            storages: storages
                .into_iter()
                .map(|(idx, name, default_location)| MlStorage {
                    idx,
                    name,
                    default_location,
                })
                .collect(),
            items,
            item_folders: item_folders
                .into_iter()
                .map(|(item, folder)| MlItemFolder { item, folder })
                .collect(),
            cues: cues.into_iter().map(|(item, kind, value)| MlCue { item, kind, value }).collect(),
            attributes: attributes
                .into_iter()
                .map(|(item, name, value)| MlAttribute { item, name, value })
                .collect(),
            restrictions: restrictions
                .into_iter()
                .map(|(item, hours, not_before, not_after)| MlRestriction {
                    item,
                    hours,
                    not_before,
                    not_after,
                })
                .collect(),
            config: config.into_iter().map(|(name, value)| MlConfig { name, value }).collect(),
            folder_config: folder_config
                .into_iter()
                .map(|(folder, name, value)| MlFolderConfig { folder, name, value })
                .collect(),
            subplaylists: subplaylists
                .into_iter()
                .map(|(idx, name, target)| MlSubplaylist {
                    idx,
                    name,
                    target_duration_sec: target.unwrap_or(0),
                })
                .collect(),
            templates: hour_templates,
            music_templates,
            template_assignments,
            music_template_assignments,
            campaigns: campaigns
                .into_iter()
                .map(|r| MlCampaign {
                    item: r.0,
                    campaign: r.1,
                    description: r.2,
                    priority: r.3.unwrap_or(0),
                    not_before: r.4,
                    not_after: r.5,
                    enabled: r.6.is_some_and(|e| e != 0),
                })
                .collect(),
            campaign_entries: campaign_entries
                .into_iter()
                .map(|(item, campaign, weekday, hour, block)| MlCampaignEntry {
                    item,
                    campaign,
                    weekday,
                    hour,
                    block,
                })
                .collect(),
        })
    }

    /// La premiere tranche non vide a partir de `from`, et le debut de la suivante ; `None` a la fin.
    async fn next_log_rows(&self, from: Option<DateTime>) -> std::result::Result<Option<(Vec<PlayLogRow>, DateTime)>, DbError> {
        let mut db = self.db.context();
        let first = format!("SELECT {} FROM playlistlog", date("MIN(starttime)"));
        let start: Option<Option<DateTime>> = match from {
            Some(from) => db.scalar(&format!("{first} WHERE starttime >= ?"), &params![from]).await?,
            None => db.scalar(&first, &params![]).await?,
        };
        let Some(start) = start.flatten() else { return Ok(None) };
        let end = start + LOG_SPAN;
        let columns = [
            date("starttime"),
            text_or_null("studio"),
            int("item"),
            text_or_null("uniqueid"),
            double("duration"),
            int("listeners_start"),
            int("listeners_stop"),
        ];
        let sql = format!(
            "SELECT {} FROM playlistlog WHERE starttime >= ? AND starttime < ? ORDER BY starttime",
            columns.join(", ")
        );
        Ok(Some((db.rows(&sql, &params![start, end]).await?, end)))
    }
}

impl MairListSource for MySqlMairListSource {
    fn load(&self) -> BoxFuture<'_, Result<MairListSnapshot>> {
        Box::pin(async { Ok(self.load_all().await?) })
    }

    /// Par tranches d'un mois : rien ne garde toute la table en memoire, et aucune requete ne dure.
    fn play_log(&self, from_local: Option<DateTime>) -> PlayLogStream<'_> {
        let start = (VecDeque::new(), Some(from_local));
        Box::pin(stream::try_unfold(start, move |(mut rows, mut next)| async move {
            while rows.is_empty() {
                let Some(from) = next else { return Ok(None) };
                match self.next_log_rows(from).await? {
                    Some((page, end)) => {
                        rows = VecDeque::from(page);
                        next = Some(Some(end));
                    }
                    None => next = None,
                }
            }
            let row: Option<PlayLogRow> = rows.pop_front();
            Ok(row.map(|r| {
                let line = MlPlayLog {
                    start_local: r.0,
                    studio: r.1,
                    item: r.2,
                    unique_id: r.3,
                    duration: r.4,
                    listeners_start: r.5,
                    listeners_stop: r.6,
                };
                (line, (rows, next))
            }))
        }))
    }
}
