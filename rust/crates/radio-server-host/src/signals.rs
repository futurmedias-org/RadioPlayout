//! SIGINT (Ctrl+C) et SIGTERM (kill, docker stop, systemd) demandent le meme arret propre.

use std::time::Duration;

use tokio_util::sync::CancellationToken;

/// Le jeton tombe au premier signal, ou apres `minutes` (0 : jamais).
pub fn stop_requested(minutes: i32) -> CancellationToken {
    let stop = CancellationToken::new();
    let requested = stop.clone();
    // Pose tout de suite : un signal arrive avant l'attente n'est pas perdu.
    let signals = Signals::listen();
    tokio::spawn(async move {
        tokio::select! {
            () = signals.first() => {}
            () = after(minutes) => {}
        }
        requested.cancel();
    });
    stop
}

async fn after(minutes: i32) {
    match u64::try_from(minutes) {
        Ok(minutes) if minutes > 0 => tokio::time::sleep(Duration::from_secs(minutes * 60)).await,
        _ => std::future::pending().await,
    }
}

#[cfg(unix)]
struct Signals(Vec<tokio::signal::unix::Signal>);

#[cfg(unix)]
impl Signals {
    fn listen() -> Self {
        use tokio::signal::unix::{SignalKind, signal};
        Signals(
            [SignalKind::interrupt(), SignalKind::terminate()]
                .into_iter()
                .filter_map(|kind| signal(kind).ok())
                .collect(),
        )
    }

    async fn first(mut self) {
        std::future::poll_fn(|context| {
            let received = self.0.iter_mut().any(|signal| signal.poll_recv(context).is_ready());
            if received {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await;
    }
}

#[cfg(not(unix))]
struct Signals;

#[cfg(not(unix))]
impl Signals {
    fn listen() -> Self {
        Signals
    }

    async fn first(self) {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}
