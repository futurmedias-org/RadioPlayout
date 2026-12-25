//! Client HTTP/1.1 minimal : la requete part telle que le test l'ecrit, la reponse se lit telle qu'elle arrive.

use std::io::Read;
use std::sync::Arc;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::CryptoProvider;
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{ClientConfig, DigitallySignedStruct, Error, SignatureScheme, crypto};

pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e} : {} {}", self.status, self.text()))
    }

    /// Le DTO d'une reponse reussie.
    #[track_caller]
    pub fn dto<T: serde::de::DeserializeOwned>(&self) -> T {
        assert_eq!(self.status, 200, "{}", self.text());
        radio_contracts::json::WEB
            .from_str(&self.text())
            .unwrap_or_else(|e| panic!("{e} : {}", self.text()))
    }

    /// Le corps d'un refus avec ce code.
    #[track_caller]
    pub fn refusal(&self, status: u16) -> radio_contracts::ApiErrorDto {
        assert_eq!(self.status, status, "{}", self.text());
        radio_contracts::json::WEB
            .from_str(&self.text())
            .unwrap_or_else(|e| panic!("{e} : {}", self.text()))
    }

    /// Le corps, decompresse.
    pub fn content(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self.header("content-encoding") {
            Some("br") => _ = brotli::Decompressor::new(&*self.body, 4096).read_to_end(&mut out).unwrap(),
            Some("gzip") => _ = flate2::read::GzDecoder::new(&*self.body).read_to_end(&mut out).unwrap(),
            _ => out.clone_from(&self.body),
        }
        out
    }

    /// « a.b.0 » : une valeur du corps JSON ; « location », « location:code » : la redirection, un de ses parametres ; « header:nom » ; « cookie:nom » ; « refresh » :
    /// l'adresse d'une page de relais.
    pub fn read(&self, at: &str) -> String {
        if let Some(name) = at.strip_prefix("header:") {
            return self.header(name).unwrap().to_owned();
        }
        if at == "location" {
            return self.header("location").unwrap().to_owned();
        }
        if let Some(name) = at.strip_prefix("location:") {
            let query = self.header("location").unwrap().split_once('?').unwrap().1;
            let value = query.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')).unwrap();
            return percent_encoding::percent_decode_str(value).decode_utf8().unwrap().into_owned();
        }
        if let Some(name) = at.strip_prefix("cookie:") {
            let cookies = self.headers.iter().filter(|(n, _)| n == "set-cookie");
            let value = cookies
                .map(|(_, v)| v)
                .find_map(|v| v.strip_prefix(name)?.strip_prefix('='))
                .unwrap();
            return value.split(';').next().unwrap().to_owned();
        }
        if at == "refresh" {
            let text = self.text();
            let link = text.split_once("content=\"0;url=").unwrap().1.split('"').next().unwrap();
            return link
                .replace("&quot;", "\"")
                .replace("&#39;", "'")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&amp;", "&");
        }
        let body = self.json();
        let value = at.split('.').fold(&body, |value, key| match key.parse::<usize>() {
            Ok(index) => &value[index],
            Err(_) => &value[key],
        });
        value
            .as_str()
            .unwrap_or_else(|| panic!("{at} absent de {}", self.text()))
            .to_owned()
    }
}

/// Envoie la requete et lit la reponse jusqu'a la fin de la connexion : `Connection: close` est a la charge de l'appelant.
pub async fn send(port: u16, tls: bool, method: &str, target: &str, headers: &[(String, String)], body: &[u8]) -> Answer {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut request = format!("{method} {target} HTTP/1.1\r\n");
    for (name, value) in headers {
        request += &format!("{name}: {value}\r\n");
    }
    let request = [request.as_bytes(), b"\r\n", body].concat();
    let answer = if tls {
        let name = ServerName::try_from("localhost").unwrap();
        exchange(tls_connector(&[]).connect(name, stream).await.unwrap(), &request).await
    } else {
        exchange(stream, &request).await
    };
    parse(&answer, method == "HEAD")
}

pub async fn exchange(mut stream: impl AsyncRead + AsyncWrite + Unpin, request: &[u8]) -> Vec<u8> {
    stream.write_all(request).await.unwrap();
    let mut answer = Vec::new();
    // Une connexion fermee sans prevenir apres la reponse ne la change pas.
    _ = stream.read_to_end(&mut answer).await;
    answer
}

pub fn parse(bytes: &[u8], no_body: bool) -> Answer {
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").expect("reponse sans en-tetes");
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers: Vec<(String, String)> = lines
        .map(|l| l.split_once(':').unwrap())
        .map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let mut answer = Answer {
        status,
        headers,
        body: bytes[end + 4..].to_vec(),
    };
    assert!(!no_body || answer.body.is_empty(), "un corps apres HEAD");
    if answer.header("transfer-encoding") == Some("chunked") {
        let mut left = &answer.body[..];
        let mut all = Vec::new();
        loop {
            let line = left.windows(2).position(|w| w == b"\r\n").unwrap();
            let size = usize::from_str_radix(std::str::from_utf8(&left[..line]).unwrap(), 16).unwrap();
            if size == 0 {
                break;
            }
            all.extend_from_slice(&left[line + 2..line + 2 + size]);
            left = &left[line + 2 + size + 2..];
        }
        answer.body = all;
    }
    answer
}

/// Un client TLS qui accepte tout certificat : les tests en verifient l'empreinte.
pub fn tls_connector(alpn: &[&[u8]]) -> TlsConnector {
    #[allow(deprecated)]
    let provider = Arc::new(crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        .with_no_client_auth();
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    TlsConnector::from(Arc::new(config))
}

#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
