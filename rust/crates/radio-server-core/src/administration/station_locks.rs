//! Morceaux de `Scheduling/SchedulingService.cs` : verrous des sequences et des horloges d'une station (MariaDB), sans la programmation.

use radio_server_data::{Clock, DbError, MusicTemplate, RadioDbContext, list, params};

/// Sequences de la station, MariaDB : prises FOR UPDATE par leur cle, dans l'ordre des numeros. Pour la suppression d'une station, qui les prend avant les
/// horloges, comme toute ecriture d'horloge qui cite une sequence.
pub async fn lock_station_templates(db: &mut RadioDbContext, station_id: i32) -> Result<(), DbError> {
    if !db.is_mysql() {
        return Ok(());
    }
    let ids = db
        .query::<MusicTemplate>()
        .filter("`StationId` = ?", params![station_id])
        .columns::<i32>("`Id`")
        .await?;
    if !ids.is_empty() {
        db.rows::<i32>(
            "SELECT `Id` FROM `MusicTemplates` WHERE `StationId` = ? AND `Id` IN ? ORDER BY `Id` FOR UPDATE",
            &params![station_id, list(ids)],
        )
        .await?;
    }
    Ok(())
}

/// Horloges de la station, MariaDB : prises FOR UPDATE par leur cle, dans l'ordre des numeros. Rend celles qui existent encore.
pub async fn lock_station_clocks(db: &mut RadioDbContext, station_id: i32) -> Result<Vec<i32>, DbError> {
    let ids = db
        .query::<Clock>()
        .filter("`StationId` = ?", params![station_id])
        .order_by("`Id`")
        .columns::<i32>("`Id`")
        .await?;
    if !db.is_mysql() || ids.is_empty() {
        return Ok(ids);
    }
    db.rows::<i32>(
        "SELECT `Id` FROM `Clocks` WHERE `Id` IN ? ORDER BY `Id` FOR UPDATE",
        &params![list(ids)],
    )
    .await
}
