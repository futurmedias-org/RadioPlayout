//! Porte de `CartwallService.cs`.

use radio_automation::cartwall::CartwallLayout;
use radio_contracts::DateTime;
use radio_server_data::{CartwallLayoutRow, DbError, RadioDb, Tracked, params};

use crate::error::Result;

/// Disposition du cartwall par station, en base (une ligne JSON versionnee).
#[derive(Clone)]
pub struct CartwallService {
    db: RadioDb,
}

impl CartwallService {
    pub fn new(db: &RadioDb) -> Self {
        CartwallService { db: db.clone() }
    }

    /// La disposition de la station, ou la disposition de depart si aucune n'est enregistree.
    pub async fn get(&self, station_id: i32) -> std::result::Result<CartwallLayout, DbError> {
        let row = self
            .db
            .context()
            .query::<CartwallLayoutRow>()
            .filter("`StationId` = ?", params![station_id])
            .first()
            .await?;
        // JSON corrompu : on ne bloque pas le studio.
        Ok(row
            .and_then(|r| CartwallLayout::from_json(&r.json).ok())
            .unwrap_or_else(CartwallLayout::standard))
    }

    pub async fn save(&self, station_id: i32, layout: &CartwallLayout, updated_by: Option<&str>) -> Result<()> {
        let json = layout.to_json();
        CartwallLayout::from_json(&json)?; // valide avant d'ecrire
        let mut db = self.db.context();
        let found = db
            .query::<CartwallLayoutRow>()
            .filter("`StationId` = ?", params![station_id])
            .tracked_first()
            .await?;
        let existed = found.is_some();
        let mut row = found.unwrap_or_else(|| {
            Tracked::new(CartwallLayoutRow {
                station_id,
                ..Default::default()
            })
        });
        row.json = json;
        row.updated_at_utc = DateTime::utc_now();
        row.updated_by = updated_by.map(str::to_owned);
        if existed {
            db.update(&mut row).await?;
        } else {
            db.add(&mut *row).await?;
        }
        Ok(())
    }
}
