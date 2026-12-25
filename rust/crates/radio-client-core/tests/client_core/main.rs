//! Tests de `radio-client-core` : ceux du C# portés sous le même nom, et la comparaison avec les fichiers de référence écrits par le vrai client C# (`tools/reference-client-core`).

mod audio;
mod certificates;
mod fake_api;
mod golden_files;
mod golden_pure;
mod hosting;
mod local_files;
mod recorder;
mod requests;
mod scratch;
mod session;
mod settings;
mod stores;
mod sync_feed;
mod tokens;
mod vault;
mod voice_track;

use std::time::{Duration, Instant};

use radio_contracts::{DateTime, DateTimeKind};

/// Une date au format « O » de .NET, celui des fichiers de référence.
fn round_trip(date: DateTime) -> String {
    let ticks = date.ticks().rem_euclid(10_000_000);
    let z = if date.kind() == DateTimeKind::Utc { "Z" } else { "" };
    format!("{}.{ticks:07}{z}", date.naive().format("%Y-%m-%dT%H:%M:%S"))
}

/// Attend qu'une condition tienne, dix secondes au plus.
#[track_caller]
fn until(condition: impl Fn() -> bool) -> impl Future<Output = ()> {
    let caller = std::panic::Location::caller();
    async move {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(10), "délai dépassé : {caller}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
