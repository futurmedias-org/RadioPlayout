//! Les ecouteurs : HTTPS et HTTP en clair (ADR-0039), port des sondes (ADR-0042).

use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::Request;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;

use super::context::Origin;
use super::pipeline::Pipeline;

/// Ce que sert un ecouteur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerKind {
    Api,
    /// Seulement `/healthz/*`, tout le reste en 404 : joignable par le kubelet meme quand l'API en clair est fermee.
    Probes,
    /// Seulement `/metrics`, tout le reste en 404 (ADR-0052).
    Metrics,
}

pub struct Listener {
    socket: TcpListener,
    kind: ListenerKind,
    tls: Option<TlsAcceptor>,
}

/// Connexions ouvertes en meme temps sur un ecouteur : au-dela, les suivantes attendent. Chacun a les siennes, pour que les sondes repondent toujours.
const MAX_CONNECTIONS: usize = 4096;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// En-tetes d'une requete, attente entre deux requetes comprise (le delai d'inactivite de Kestrel).
const HEADERS_TIMEOUT: Duration = Duration::from_secs(130);
const MAX_HEADERS: usize = 100;
const MAX_HEADERS_SIZE: usize = 32 * 1024;
/// Ce que l'arret laisse aux requetes en cours.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

impl Listener {
    pub async fn bind(address: IpAddr, port: u16, kind: ListenerKind, tls: Option<Arc<ServerConfig>>) -> io::Result<Self> {
        let address = SocketAddr::new(address, port);
        let socket = TcpListener::bind(address)
            .await
            .map_err(|e| io::Error::new(e.kind(), format!("ecoute impossible sur {address} : {e}")))?;
        Ok(Self {
            socket,
            kind,
            tls: tls.map(TlsAcceptor::from),
        })
    }

    pub fn port(&self) -> io::Result<u16> {
        Ok(self.socket.local_addr()?.port())
    }
}

/// Les ecouteurs en service ; abandonnes, ils s'arretent.
pub struct Listeners {
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl Listeners {
    pub fn serve(listeners: Vec<Listener>, pipeline: &Arc<Pipeline>) -> Self {
        let (stop, stopping) = watch::channel(false);
        let tasks = listeners
            .into_iter()
            .map(|listener| tokio::spawn(accept(listener, pipeline.clone(), stopping.clone())))
            .collect();
        Self { stop, tasks }
    }

    /// N'accepte plus rien, laisse finir les requetes en cours, puis coupe ce qui reste.
    pub async fn stop(&mut self) {
        self.stop.send_replace(true);
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

/// Attend la demande d'arret.
async fn stopped(stopping: &mut watch::Receiver<bool>) {
    let _ = stopping.wait_for(|stop| *stop).await;
}

async fn accept(listener: Listener, pipeline: Arc<Pipeline>, mut stopping: watch::Receiver<bool>) {
    let room = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    let stop = stopping.clone();
    loop {
        let place = room.clone().acquire_owned();
        let accepted = async {
            let place = place.await.expect("jamais ferme");
            (listener.socket.accept().await, place)
        };
        tokio::select! {
            () = stopped(&mut stopping) => break,
            Some(_) = connections.join_next() => {}
            (accepted, place) = accepted => match accepted {
                Ok((stream, peer)) => {
                    let (kind, tls) = (listener.kind, listener.tls.clone());
                    let (pipeline, stop) = (pipeline.clone(), stop.clone());
                    connections.spawn(async move {
                        connection(stream, peer, kind, tls, pipeline, stop).await;
                        drop(place);
                    });
                }
                // Plus de descripteurs, par exemple : les connexions en cours en rendront.
                Err(error) => {
                    tracing::warn!("Connexion non acceptee : {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
        }
    }
    drop(listener);
    let finished = async { while connections.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(STOP_TIMEOUT, finished).await;
}

async fn connection(
    stream: TcpStream,
    peer: SocketAddr,
    kind: ListenerKind,
    tls: Option<TlsAcceptor>,
    pipeline: Arc<Pipeline>,
    stopping: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    let origin = Origin {
        address: peer.ip(),
        scope: match peer {
            SocketAddr::V6(address) => address.scope_id(),
            SocketAddr::V4(_) => 0,
        },
        https: tls.is_some(),
    };
    match tls {
        None => serve(stream, false, origin, kind, pipeline, stopping).await,
        // Une negociation abandonnee ou refusee n'interesse que le client.
        Some(acceptor) => match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
            Ok(Ok(stream)) => {
                let http2 = stream.get_ref().1.alpn_protocol() == Some(b"h2");
                serve(stream, http2, origin, kind, pipeline, stopping).await;
            }
            Ok(Err(error)) => tracing::debug!("Connexion chiffree refusee : {error}"),
            Err(_) => tracing::debug!("Connexion chiffree abandonnee"),
        },
    }
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: S,
    http2: bool,
    origin: Origin,
    kind: ListenerKind,
    pipeline: Arc<Pipeline>,
    mut stopping: watch::Receiver<bool>,
) {
    let service = service_fn(move |request: Request<Incoming>| {
        let pipeline = pipeline.clone();
        async move { Ok::<_, Infallible>(pipeline.handle(request.map(Body::new), origin, kind).await) }
    });
    let mut builder = auto::Builder::new(TokioExecutor::new());
    builder
        .http1()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADERS_TIMEOUT)
        .max_headers(MAX_HEADERS)
        .max_buf_size(MAX_HEADERS_SIZE);
    builder
        .http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(100)
        .max_header_list_size(MAX_HEADERS_SIZE as u32)
        .keep_alive_interval(Duration::from_secs(60));
    // En clair, HTTP/2 n'est jamais negocie.
    let builder = if http2 { builder.http2_only() } else { builder.http1_only() };
    let mut connection = std::pin::pin!(builder.serve_connection_with_upgrades(TokioIo::new(stream), service));
    let served = tokio::select! {
        served = connection.as_mut() => served,
        () = stopped(&mut stopping) => {
            connection.as_mut().graceful_shutdown();
            connection.await
        }
    };
    if let Err(error) = served {
        tracing::debug!("Connexion interrompue : {error}");
    }
}
