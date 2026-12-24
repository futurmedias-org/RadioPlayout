//! Recherche instantanee multi-criteres. Sur MariaDB : index FULLTEXT en mode booleen (prefixes `mot*`) ; sur SQLite (tests) : LIKE sur le texte
//! normalise. Toujours paginee.

use std::collections::HashMap;

use radio_contracts::{DateTime, MediaItemDto, MediaSearchRequest, text};

use crate::db_errors::DbError;
use crate::entities::{MediaItem, MediaItemCategory};
use crate::radio_db_context::{RadioDbContext, normalize_search_text};
use crate::sql::query::Query;
use crate::{list, params};

const IN_CATEGORY: &str = "EXISTS (SELECT 1 FROM `MediaItemCategories` WHERE `MediaItemCategories`.`MediaItemId` = `MediaItems`.`Id` AND `MediaItemCategories`.`CategoryId` IN ?)";
const IN_FOLDER: &str = "EXISTS (SELECT 1 FROM `VirtualFolderItems` WHERE `VirtualFolderItems`.`MediaItemId` = `MediaItems`.`Id` AND `VirtualFolderItems`.`VirtualFolderId` = ?)";

/// Les criteres seuls, sans tri ni pagination.
pub fn filtered<'c>(ctx: &'c mut RadioDbContext, r: &MediaSearchRequest) -> Query<'c, MediaItem> {
    let mysql = ctx.is_mysql();
    let now = DateTime::utc_now();
    let mut q = ctx.query::<MediaItem>().filter("`StationId` = ?", params![r.station_id]);
    q = match r.filter.as_deref().unwrap_or_default().to_lowercase().as_str() {
        "missing" => q.filter("`IsMissing` = ?", params![true]),
        "disabled" => q.filter("`IsEnabled` = ? AND `IsMissing` = ?", params![false, false]),
        // toutes les fiches hors diffusion, fichier present ou non (l'ancienne corbeille, ADR-0035)
        "trash" => q.filter("`IsEnabled` = ?", params![false]),
        "expired" => q.filter("`EndDate` < ?", params![now]),
        "recent" => q.filter(
            "`AddedAt` >= ? AND `IsMissing` = ?",
            params![now.add_ms(-7 * 24 * 3_600_000), false],
        ),
        "all" => q,
        _ => q
            .filter_if(!r.include_missing, "`IsMissing` = ? AND `IsEnabled` = ?", params![false, true])
            .filter_if(
                !r.include_expired,
                "(`StartDate` IS NULL OR `StartDate` <= ?) AND (`EndDate` IS NULL OR `EndDate` >= ?)",
                params![now, now],
            ),
    };
    if let Some(kind) = r.kind {
        q = q.filter("`Kind` = ?", params![kind]);
    }
    // include_secondary (contrat 1.33) : les titres qui sont aussi dans la categorie ; sans lui, la categorie principale seule (comme avant).
    let categories = r
        .category_ids
        .clone()
        .filter(|c| !c.is_empty())
        .or_else(|| r.category_id.map(|c| vec![c]));
    if let Some(categories) = categories.map(list) {
        q = if r.include_secondary {
            q.filter(
                format!("`CategoryId` IN ? OR {IN_CATEGORY}"),
                params![categories.clone(), categories],
            )
        } else {
            q.filter("`CategoryId` IN ?", params![categories])
        };
    }
    for (value, sql) in [
        (r.virtual_folder_id, IN_FOLDER),
        (r.year_from, "`Year` >= ?"),
        (r.year_to, "`Year` <= ?"),
        (r.bpm_from, "`Bpm` >= ?"),
        (r.bpm_to, "`Bpm` <= ?"),
    ] {
        if let Some(value) = value {
            q = q.filter(sql, params![value]);
        }
    }
    for (value, sql) in [(&r.language, "`Language` = ?"), (&r.mood, "`Mood` = ?")] {
        q = q.filter_if(!text::is_blank(value.as_deref()), sql, params![value.as_deref()]);
    }

    let words = normalize_search_text(&[r.text.as_deref()]);
    let tokens: Vec<&str> = words.split(' ').filter(|t| !t.is_empty()).collect();
    if mysql && !tokens.is_empty() && tokens.iter().all(|t| text::len(t) >= 2) {
        // Mode booleen : tous les mots requis, correspondance par prefixe.
        let expression = tokens.iter().map(|t| format!("+{t}*")).collect::<Vec<_>>().join(" ");
        q = q.filter("MATCH (`SearchText`) AGAINST (? IN BOOLEAN MODE) > 0", params![expression]);
    } else {
        for token in tokens {
            q = q.filter("`SearchText` LIKE ?", params![format!("%{token}%")]);
        }
    }
    q
}

/// Criteres, tri et pagination (1 000 lignes au plus).
pub fn build<'c>(ctx: &'c mut RadioDbContext, r: &MediaSearchRequest) -> Query<'c, MediaItem> {
    let (column, then) = match r.order_by.as_deref().unwrap_or_default().to_lowercase().as_str() {
        "artist" => ("`Artist`", ", `Title`"),
        "title" => ("`Title`", ""),
        "year" => ("`Year`", ""),
        "added" => ("`AddedAt`", ""),
        "lastplayed" => ("`LastPlayedAt`", ""),
        "duration" => ("`DurationMs`", ""),
        "album" => ("`Album`", ", `Artist`, `Title`"),
        "kind" => ("`Kind`", ", `Artist`, `Title`"),
        _ => ("", ""),
    };
    let order = match column {
        "" => "`Artist`, `Title`".to_owned(),
        column => format!("{column}{}{then}", if r.descending { " DESC" } else { "" }),
    };
    // L'identifiant departage les ex aequo (meme annee, meme artiste et titre) : d'une page a l'autre, aucune ligne ne saute ni ne revient.
    filtered(ctx, r)
        .order_by(&order)
        .order_by("`Id`")
        .skip(r.skip.max(0).into())
        .take(r.take.clamp(1, 1000).into())
}

pub async fn run(ctx: &mut RadioDbContext, r: &MediaSearchRequest) -> Result<Vec<MediaItem>, DbError> {
    build(ctx, r).to_list().await
}

/// Nombre d'elements qui repondent aux criteres : jamais borne par la taille d'une page.
pub async fn count(ctx: &mut RadioDbContext, r: &MediaSearchRequest) -> Result<i64, DbError> {
    filtered(ctx, r).count().await
}

/// Lignes d'une page de liste. La forme d'onde ne sort jamais de la base : 11 Ko en moyenne par element, soit des dizaines de Mo pour rien quand le poste
/// charge une mediatheque de plusieurs milliers de titres sur la base de l'antenne.
pub async fn page_items(ctx: &mut RadioDbContext, r: &MediaSearchRequest) -> Result<Vec<MediaItemDto>, DbError> {
    let rows = build(ctx, r).to_list_without(&["WaveformPeaks"]).await?;
    with_secondary(ctx, rows.iter().map(to_dto).collect()).await
}

/// Les memes lignes avec leurs categories secondaires (contrat 1.33), dans l'ordre de leur ajout : une requete pour toute la liste (1 000 lignes au plus).
/// Un poste plus ancien ignore le champ.
pub async fn with_secondary(ctx: &mut RadioDbContext, mut items: Vec<MediaItemDto>) -> Result<Vec<MediaItemDto>, DbError> {
    let mut secondary: HashMap<i64, Vec<i32>> = HashMap::new();
    if !items.is_empty() {
        let rows = ctx
            .query::<MediaItemCategory>()
            .filter("`MediaItemId` IN ?", params![list(items.iter().map(|m| m.id))])
            .order_by("`AddedAt`, `CategoryId`")
            .columns::<(i64, i32)>("`MediaItemId`, `CategoryId`")
            .await?;
        for (item, category) in rows {
            secondary.entry(item).or_default().push(category);
        }
    }
    for item in &mut items {
        item.secondary_category_ids = Some(secondary.get(&item.id).cloned().unwrap_or_default());
    }
    Ok(items)
}

pub fn to_dto(m: &MediaItem) -> MediaItemDto {
    MediaItemDto {
        id: m.id,
        station_id: m.station_id,
        kind: m.kind,
        category_id: m.category_id,
        title: m.title.clone(),
        artist: m.artist.clone(),
        album: m.album.clone(),
        year: m.year,
        duration_ms: m.duration_ms,
        cues: m.effective_cues(),
        loudness_lufs: m.loudness_lufs,
        file_path: m.file_path.clone(),
        is_missing: m.is_missing,
        added_at: m.added_at,
        last_played_at: m.last_played_at,
        play_count: m.play_count,
        start_date: m.start_date,
        end_date: m.end_date,
        secondary_category_ids: None,
    }
}
