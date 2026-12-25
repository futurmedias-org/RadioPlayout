//! « Tester la connexion » d'une sortie de diffusion (ADR-0041) : le serveur se connecte au serveur de streaming avec les reglages donnes,
//! s'authentifie comme source, lit la reponse, puis referme sans rien diffuser. Le resultat est une phrase francaise : mot de passe refuse,
//! point de montage occupe, adresse introuvable (DNS), connexion refusee, delai depasse, reponse inattendue. Jamais d'erreur vers l'appelant.

use std::io;
use std::time::{Duration, Instant};

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, OutputTestOutcome, OutputTestResultDto, StreamServerKind, text};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::ffmpeg_stream_encoder::FfmpegStreamEncoder;
use crate::stream_sinks::{
    ConnectError, REPLY_TIMEOUT, connect_tcp, contains_ignore_case, read_error, shoutcast_login, shoutcast_source_port,
    shoutcast_stream_id, write_error,
};
use crate::support::{basic, io_message};

struct Verdict {
    outcome: OutputTestOutcome,
    message: String,
    detail: Option<String>,
}

fn verdict(outcome: OutputTestOutcome, message: impl Into<String>, detail: Option<&str>) -> Verdict {
    Verdict {
        outcome,
        message: message.into(),
        detail: detail.map(str::to_owned),
    }
}

/// Essai d'une sortie ; `timeout` : 8 s par defaut. Abandonner la future annule l'essai et ferme la connexion.
pub async fn test(profile: &EncoderProfileDto, timeout: Option<TimeSpan>) -> OutputTestResultDto {
    let started = Instant::now();
    let v = run(profile, timeout.unwrap_or(TimeSpan::from_secs(8))).await;
    OutputTestResultDto {
        success: v.outcome == OutputTestOutcome::Ok,
        outcome: v.outcome,
        message: v.message,
        detail: v.detail,
        elapsed_ms: started.elapsed().as_millis() as i32,
    }
}

async fn run(p: &EncoderProfileDto, timeout: TimeSpan) -> Verdict {
    use OutputTestOutcome as O;
    let shoutcast = p.server_kind == StreamServerKind::Shoutcast;
    if text::is_blank(Some(&p.host)) {
        return verdict(O::Invalid, "Indiquez l'adresse du serveur.", None);
    }
    if !(1..=65535).contains(&p.port) {
        return verdict(O::Invalid, "Port invalide (1 à 65535).", None);
    }
    if p.server_kind == StreamServerKind::Icecast2 && text::is_blank(Some(&p.mount)) {
        return verdict(O::Invalid, "Indiquez le point de montage (par exemple /live).", None);
    }

    // Le port que prendra le flux. La version C# essayait le port de base pour les montages « 0 » ou negatifs, que le flux envoie sur port + 1.
    let port = if shoutcast {
        shoutcast_source_port(p.port, shoutcast_stream_id(&p.mount))
    } else {
        p.port
    };
    let (host, seconds) = (&p.host, timeout.total_seconds());
    let mut stream = match connect_tcp(host, port, timeout.to_duration()).await {
        Ok(stream) => stream,
        Err(ConnectError::TimedOut) => {
            return verdict(
                O::Timeout,
                format!("Le serveur {host}:{port} ne répond pas ({seconds:.0} s) : vérifiez l'adresse, le port et le pare-feu."),
                None,
            );
        }
        Err(ConnectError::Dns(message)) => {
            return verdict(
                O::DnsFailure,
                format!("Adresse introuvable : « {host} » ne correspond à aucun serveur (DNS). Vérifiez l'orthographe."),
                Some(&message),
            );
        }
        Err(ConnectError::Argument(message, kind)) => return verdict(O::Unexpected, format!("Test impossible : {message}"), Some(kind)),
        Err(ConnectError::Io(error)) => return refused(p, &error),
    };
    let tested = if shoutcast {
        try_shoutcast(p, &mut stream, timeout).await
    } else {
        try_icecast(p, &mut stream, timeout).await
    };
    tested.unwrap_or_else(|message| {
        if message == REPLY_TIMEOUT {
            return verdict(
                O::Timeout,
                format!(
                    "{host}:{} accepte la connexion mais ne répond pas ({seconds:.0} s) : est-ce bien un serveur Icecast ?",
                    p.port
                ),
                Some(&message),
            );
        }
        verdict(O::Unexpected, format!("Test impossible : {message}"), Some("IOException"))
    })
}

fn refused(p: &EncoderProfileDto, error: &io::Error) -> Verdict {
    let message = io_message(error);
    match error.kind() {
        io::ErrorKind::ConnectionRefused => verdict(
            OutputTestOutcome::ConnectionRefused,
            format!(
                "Connexion refusée par {} : rien n'écoute sur le port {} (port, serveur arrêté ou pare-feu).",
                p.host, p.port
            ),
            Some(&message),
        ),
        io::ErrorKind::TimedOut | io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable => verdict(
            OutputTestOutcome::Timeout,
            format!("Le serveur {}:{} est injoignable (réseau ou pare-feu).", p.host, p.port),
            Some(&message),
        ),
        _ => verdict(
            OutputTestOutcome::Unexpected,
            format!("Test impossible : {message}"),
            Some("SocketException"),
        ),
    }
}

async fn try_icecast(p: &EncoderProfileDto, stream: &mut TcpStream, timeout: TimeSpan) -> Result<Verdict, String> {
    use OutputTestOutcome as O;
    let (host, mount) = (&p.host, slash(&p.mount));
    let request = format!(
        "SOURCE {mount} HTTP/1.0\r\nHost: {host}:{}\r\nAuthorization: Basic {}\r\nUser-Agent: RadioPlayout/1.0 (test de connexion)\r\nContent-Type: {}\r\nice-public: 0\r\n\r\n",
        p.port,
        basic(&p.user, &p.password),
        FfmpegStreamEncoder::content_type(p.codec)
    );
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|e| write_error(&e).to_string())?;
    let response = read_response(stream, timeout, false).await?;
    let first = response.split('\n').next().unwrap_or_default().trim();
    let status = first.split(' ').nth(1).and_then(text::parse_int).unwrap_or(0);
    let lower = response.to_lowercase();
    if status == 200 || status == 100 {
        return Ok(verdict(
            O::Ok,
            format!(
                "Connexion réussie : {host}:{}{mount} accepte la source (utilisateur « {} »). La connexion de test a été refermée sans rien diffuser.",
                p.port, p.user
            ),
            Some(first),
        ));
    }
    if first.is_empty() {
        return Ok(verdict(
            O::Unexpected,
            format!(
                "{host}:{} a fermé la connexion sans répondre : est-ce bien un serveur Icecast ?",
                p.port
            ),
            None,
        ));
    }
    Ok(match status {
        401 => verdict(
            O::AuthRefused,
            format!("Mot de passe refusé par {host} (401) : vérifiez l'utilisateur (souvent « source ») et le mot de passe source."),
            Some(first),
        ),
        403 if ["in use", "already", "utilis"].iter().any(|word| lower.contains(word)) => verdict(
            O::MountInUse,
            format!(
                "Point de montage {mount} déjà utilisé : une autre source l'alimente (ancienne chaîne, autre encodeur). Le serveur n'accepte qu'une source par point de montage."
            ),
            Some(first),
        ),
        403 => verdict(
            O::Rejected,
            "Refusé par le serveur (403) : point de montage non autorisé pour ce compte, ou format refusé.",
            Some(body(&response).unwrap_or(first)),
        ),
        404 => verdict(
            O::Rejected,
            format!("Point de montage {mount} inconnu du serveur (404)."),
            Some(first),
        ),
        _ if contains_ignore_case(first.get(..3).unwrap_or_default(), "icy") || lower.contains("shoutcast") => verdict(
            O::Unexpected,
            "Ce serveur répond comme un SHOUTcast : choisissez le type SHOUTcast.",
            Some(first),
        ),
        _ => verdict(O::Unexpected, format!("Réponse inattendue du serveur : {first}"), body(&response)),
    })
}

async fn try_shoutcast(p: &EncoderProfileDto, stream: &mut TcpStream, timeout: TimeSpan) -> Result<Verdict, String> {
    use OutputTestOutcome as O;
    let login = shoutcast_login(&p.password, shoutcast_stream_id(&p.mount));
    stream.write_all(&login).await.map_err(|e| write_error(&e).to_string())?;
    let reply = read_response(stream, timeout, true).await?;
    let reply = reply.trim();
    Ok(if contains_ignore_case(reply.get(..2).unwrap_or_default(), "ok") {
        verdict(
            O::Ok,
            format!(
                "Connexion réussie : SHOUTcast {}:{} accepte le mot de passe. La connexion de test a été refermée sans rien diffuser.",
                p.host, p.port
            ),
            Some(reply),
        )
    } else if reply.is_empty() || contains_ignore_case(reply, "invalid password") {
        verdict(O::AuthRefused, "Mot de passe refusé par le serveur SHOUTcast.", Some(reply))
    } else if contains_ignore_case(reply, "in use") || contains_ignore_case(reply, "already") {
        verdict(O::MountInUse, "Ce flux SHOUTcast a déjà une source.", Some(reply))
    } else {
        verdict(
            O::Unexpected,
            format!("Réponse inattendue du serveur SHOUTcast : {reply}"),
            Some(reply),
        )
    })
}

/// En-tetes et debut du corps (Icecast met la raison d'un 403 dans le corps : « Mountpoint in use »), ou la premiere ligne.
async fn read_response(stream: &mut TcpStream, timeout: TimeSpan, line_only: bool) -> Result<String, String> {
    let mut response = String::new();
    let mut buf = [0u8; 1024];
    let mut limit = tokio::time::Instant::now() + timeout.to_duration();
    while response.len() < 8192 {
        match tokio::time::timeout_at(limit, stream.read(&mut buf)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => response.push_str(&String::from_utf8_lossy(&buf[..n])),
            // Ce qui est deja lu suffit a conclure.
            Ok(Err(_)) | Err(_) if !response.is_empty() => break,
            Ok(Err(error)) => return Err(read_error(&error).to_string()),
            Err(_) => return Err(REPLY_TIMEOUT.to_owned()),
        }
        if line_only && response.contains('\n') {
            break;
        }
        if response.contains("\r\n\r\n") {
            // 200 : rien d'autre a attendre ; erreur : laisser arriver le corps (court) avant de conclure.
            if response.contains(" 200") || response.starts_with("HTTP/1.1 100") {
                break;
            }
            limit = tokio::time::Instant::now() + Duration::from_millis(300);
        }
    }
    Ok(response)
}

fn body(response: &str) -> Option<&str> {
    let (_, body) = response.split_once("\r\n\r\n")?;
    let body = text::truncate(body.trim(), 200);
    (!body.is_empty()).then_some(body)
}

fn slash(mount: &str) -> String {
    if text::is_blank(Some(mount)) {
        "/".to_owned()
    } else if mount.starts_with('/') {
        mount.trim().to_owned()
    } else {
        format!("/{}", mount.trim())
    }
}
