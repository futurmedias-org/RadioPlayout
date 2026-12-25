//! `playlist fill` et `playlist show` : la playlist d'antenne telle qu'elle est en base.

use std::sync::Arc;
use std::time::Duration;

use chrono::{Days, Local, NaiveTime, TimeZone as _, Utc};
use radio_automation::EntryTiming;
use radio_automation::backtiming::{self, BacktimingOptions};
use radio_contracts::DateTime;
use radio_server_core::{DurableWriter, DurableWriterOptions, PlaylistStore};
use radio_server_data::{MediaItem, params};
use tracing::instrument::WithSubscriber;
use tracing::subscriber::NoSubscriber;

use super::Cli;
use super::format::{self, machine, mm_ss, timing_label};
use crate::error::Result;

const FLUSH: Duration = Duration::from_secs(10);

pub fn writer(cli: &Cli<'_>) -> Result<Arc<DurableWriter>> {
    Ok(Arc::new(DurableWriter::new(cli.db()?.clone(), DurableWriterOptions::default())))
}

/// Ecrit ce qui attend, puis arrete l'ecriture.
pub async fn finish(writer: &DurableWriter) {
    if !writer.flush(FLUSH).await {
        tracing::warn!("Playlist non ecrite : base injoignable ({})", format::or_null(writer.last_error()));
    }
    writer.dispose().await;
}

pub async fn fill(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let db = cli.db()?;
    let count = cli.options.int("count", 20).max(0);
    let mut context = db.context();
    let items = context
        .query::<MediaItem>()
        .filter(
            "`StationId` = ? AND NOT `IsMissing` AND `IsEnabled` AND `DuplicateOfId` IS NULL",
            params![station.id],
        )
        .order_by("`LastPlayedAt`, `Id`")
        .take(count.into())
        .to_list()
        .await?;
    if items.is_empty() {
        tracing::warn!("Aucun element en mediatheque : scanner d'abord");
        return Ok(1);
    }
    let writer = writer(cli)?;
    let store = PlaylistStore::new(station.id, db, writer.clone());
    let playlist = store.load().await?;
    let hard_at = cli.options.get("hard").and_then(format::time).and_then(next_occurrence);
    for (index, item) in items.iter().enumerate() {
        let fixed = hard_at.filter(|_| index == items.len() / 2);
        let timing = if fixed.is_some() { EntryTiming::Hard } else { EntryTiming::Normal };
        playlist.append(PlaylistStore::from_media(item, timing, fixed));
    }
    finish(&writer).await;
    let hard = hard_at
        .map(|at| format!(" (heure fixe {} UTC au milieu)", at.naive().format("%H:%M")))
        .unwrap_or_default();
    tracing::info!("{} element(s) ajoutes a la playlist de {}{hard}", items.len(), station.code);
    Ok(0)
}

/// Prochain passage de cette heure, a l'horloge de la machine.
fn next_occurrence(time: NaiveTime) -> Option<DateTime> {
    let now = Local::now();
    let today = now.naive_local().date();
    let at = |day: chrono::NaiveDate| Local.from_local_datetime(&day.and_time(time)).earliest();
    let next = at(today)
        .filter(|at| *at >= now)
        .or_else(|| at(today.checked_add_days(Days::new(1))?))?;
    Some(next.with_timezone(&Utc).into())
}

pub async fn show(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let writer = writer(cli)?;
    let playlist = PlaylistStore::new(station.id, cli.db()?, writer.clone())
        .load()
        .with_subscriber(NoSubscriber::default())
        .await?;
    let result = playlist.with(|entries| backtiming::compute(entries, DateTime::utc_now(), None, &BacktimingOptions::default()));
    for e in playlist.snapshot() {
        let at = e.scheduled_at_utc.map(|at| machine(at, "%H:%M:%S")).unwrap_or_default();
        let timing = timing_label(e.timing.value());
        let status = format!("{:?}", e.status);
        let length = mm_ss(e.air_length().total_milliseconds() as i64);
        let note = e.note.as_deref().unwrap_or_default();
        say!(
            "{:>5} {at:>8} {timing} {status:<8} {:<10} {:<24} {:<36} {length} {note}",
            e.id,
            e.kind,
            e.artist,
            e.title
        );
    }
    for conflict in &result.conflicts {
        say!("  ! {:?}: {}", conflict.kind, conflict.message);
    }
    writer.dispose().await;
    Ok(0)
}
