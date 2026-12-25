//! De bout en bout contre le vrai serveur C#, lancé ici sur une base SQLite jetable, en boucle locale. Ignorés par défaut : ils demandent .NET, ffmpeg et le serveur publié.
//!
//! ```text
//! dotnet publish src/Server/Radio.Server.Host -c Release -o <dossier>
//! RADIO_CSHARP_SERVER=<dossier>/radio-server.dll cargo test -p radio-client-core --test live_server -- --ignored
//! ```
//!
//! Contre le serveur Rust : `RADIO_RUST_SERVER=<dossier>/radio-server`, à la place de `RADIO_CSHARP_SERVER` ; il tourne alors avec sa génération automatique.

#[path = "../client_core/scratch.rs"]
mod scratch;

mod air;
mod programming;
mod server;
mod sessions;
mod studio;

use std::time::{Duration, Instant};

/// Attend qu'une condition tienne.
#[track_caller]
fn within(seconds: u64, condition: impl Fn() -> bool) -> impl Future<Output = ()> {
    let caller = std::panic::Location::caller();
    async move {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(seconds), "délai dépassé : {caller}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
