use std::error::Error;
use std::io;

use super::io_message;

/// Tout client HTTP du serveur part d'ici : comme `HttpClient`, sans `Accept-Encoding`, qu'une autre crate peut activer dans reqwest pour tout le programme.
pub(crate) fn http_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder().no_gzip().no_brotli().no_deflate().no_zstd()
}

/// Nature d'un echec reseau : ce que .NET lit dans `HttpRequestError` et `SocketException`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HttpFailure {
    Timeout,
    /// Nom introuvable.
    Dns,
    /// Personne n'ecoute a cette adresse.
    Refused,
    /// Certificat refuse, poignee de main TLS impossible.
    Tls,
    /// Connexion impossible pour une autre raison.
    Connect,
    /// Echange interrompu.
    Broken,
}

pub(crate) fn http_failure(error: &reqwest::Error) -> HttpFailure {
    if error.is_timeout() {
        return HttpFailure::Timeout;
    }
    let mut source = error.source();
    while let Some(inner) = source {
        if inner.to_string().starts_with("dns error") {
            return HttpFailure::Dns;
        }
        if let Some(io) = inner.downcast_ref::<io::Error>() {
            match io.kind() {
                io::ErrorKind::ConnectionRefused => return HttpFailure::Refused,
                io::ErrorKind::TimedOut => return HttpFailure::Timeout,
                // rustls rend ses refus sous cette forme, sans code du systeme.
                io::ErrorKind::InvalidData if error.is_connect() => return HttpFailure::Tls,
                _ => {}
            }
        }
        source = cause_of(inner);
    }
    if error.is_connect() {
        HttpFailure::Connect
    } else {
        HttpFailure::Broken
    }
}

/// `source()` d'une `io::Error` saute l'erreur qu'elle enveloppe : c'est elle qui dit pourquoi.
fn cause_of<'e>(error: &'e (dyn Error + 'static)) -> Option<&'e (dyn Error + 'static)> {
    let wrapped = error.downcast_ref::<io::Error>().and_then(io::Error::get_ref);
    wrapped.map(|e| e as &(dyn Error + 'static)).or_else(|| error.source())
}

/// Message de `HttpClient` quand il se deduit : la cause du systeme et l'adresse.
pub(crate) fn http_message(error: &reqwest::Error) -> String {
    if let Some(status) = error.status() {
        let reason = status.canonical_reason().unwrap_or_default();
        return format!("Response status code does not indicate success: {} ({reason}).", status.as_u16());
    }
    let address = error.url().filter(|_| error.is_connect()).map(|u| {
        let port = u.port_or_known_default().unwrap_or_default();
        format!(" ({}:{port})", u.host_str().unwrap_or_default())
    });
    let mut cause: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(current) = cause {
        if let Some(io) = current.downcast_ref::<io::Error>() {
            let message = io_message(io);
            let message = message.strip_prefix("failed to lookup address information: ").unwrap_or(&message);
            return format!("{message}{}", address.unwrap_or_default());
        }
        cause = cause_of(current);
    }
    // Sans l'adresse, que reqwest ajoute a la fin.
    let text = error.to_string();
    text.split(" for url (").next().unwrap_or_default().to_owned()
}
