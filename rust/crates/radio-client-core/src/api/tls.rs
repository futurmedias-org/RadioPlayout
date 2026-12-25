//! Poignée de main TLS sous la règle de certificat du poste. Pas d'équivalent dans `src/` : ce module tient lieu de `SslStream` et de son rappel de validation.

use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{ClientConfig, Resumption};
use rustls::crypto::{CryptoProvider, ring};
use rustls::{CertificateError, DigitallySignedStruct, PeerMisbehaved, SignatureScheme};
use rustls_pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use webpki::RawPublicKeyEntity;

use super::server_certificate_policy::ServerCertificatePolicy;
use crate::error::{Error, Result};

pub(super) fn client_config(host: String, port: u16, policy: Option<Arc<ServerCertificatePolicy>>) -> Result<ClientConfig> {
    let failed = |e: rustls::Error| Error::Http(format!("TLS : {e}"));
    // Pas d'échange de clés post-quantique avec cette bibliothèque : .NET 8 n'en a pas non plus. L'autre demande un compilateur C et NASM pour chaque système.
    #[expect(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let verifier = Verifier {
        system: rustls_platform_verifier::Verifier::new(provider.clone()).map_err(failed)?,
        provider: provider.clone(),
        host,
        port,
        policy,
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(failed)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // Une session TLS reprise ne présente pas de certificat : l'empreinte ne serait pas vérifiée.
    config.resumption = Resumption::disabled();
    Ok(config)
}

/// Chaîne jugée par le système ; quand il la refuse, la politique du poste décide (empreinte). Sans politique, le refus du système suffit.
struct Verifier {
    system: rustls_platform_verifier::Verifier,
    provider: Arc<CryptoProvider>,
    host: String,
    port: u16,
    policy: Option<Arc<ServerCertificatePolicy>>,
}

impl fmt::Debug for Verifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Verifier({}:{})", self.host, self.port)
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let system = self
            .system
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now);
        let Some(policy) = &self.policy else { return system };
        if policy.validate(&self.host, self.port, Some(end_entity), system.is_ok()) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(CertificateError::ApplicationVerificationFailure.into())
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let spki = public_key(cert)?;
        let key = RawPublicKeyEntity::try_from(&spki).map_err(|_| CertificateError::BadEncoding)?;
        let algorithms = &self.provider.signature_verification_algorithms;
        let (_, candidates) = algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == dss.scheme)
            .ok_or(PeerMisbehaved::SignedHandshakeWithUnadvertisedSigScheme)?;
        // En TLS 1.2, un même nom d'algorithme vaut pour plusieurs courbes : la clé dit laquelle.
        if candidates
            .iter()
            .any(|algorithm| key.verify_signature(*algorithm, message, dss.signature()).is_ok())
        {
            Ok(HandshakeSignatureValid::assertion())
        } else {
            Err(CertificateError::BadSignature.into())
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature_with_raw_key(
            message,
            &public_key(cert)?,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// La clé publique, lue dans le certificat sans autre exigence : un certificat épinglé peut être d'une forme que la bibliothèque refuse (version 1, extension inconnue) et que .NET accepte.
fn public_key<'a>(cert: &'a CertificateDer<'_>) -> Result<SubjectPublicKeyInfoDer<'a>, rustls::Error> {
    find_public_key(cert)
        .map(SubjectPublicKeyInfoDer::from)
        .ok_or_else(|| CertificateError::BadEncoding.into())
}

/// Certificate ::= SEQUENCE { tbs SEQUENCE { \[0\] version?, serial, algorithm, issuer, validity, subject, subjectPublicKeyInfo … } … }
fn find_public_key(cert: &[u8]) -> Option<&[u8]> {
    const SEQUENCE: u8 = 0x30;
    const VERSION: u8 = 0xA0;
    let certificate = element(cert, Some(SEQUENCE))?;
    let mut rest = element(certificate.content, Some(SEQUENCE))?.content;
    if rest.first() == Some(&VERSION) {
        rest = element(rest, None)?.rest;
    }
    for _ in 0..5 {
        rest = element(rest, None)?.rest;
    }
    Some(element(rest, Some(SEQUENCE))?.whole)
}

struct Element<'a> {
    whole: &'a [u8],
    content: &'a [u8],
    rest: &'a [u8],
}

/// Un élément DER en tête de `der`, de la balise demandée.
fn element(der: &[u8], tag: Option<u8>) -> Option<Element<'_>> {
    let (&found, after_tag) = der.split_first()?;
    if tag.is_some_and(|t| t != found) {
        return None;
    }
    let (&first, mut after_length) = after_tag.split_first()?;
    let mut length = usize::from(first);
    if first >= 0x80 {
        let count = usize::from(first & 0x7F);
        if !(1..=4).contains(&count) {
            return None;
        }
        let (digits, after) = after_length.split_at_checked(count)?;
        length = digits.iter().fold(0, |n, d| n << 8 | usize::from(*d));
        after_length = after;
    }
    let (content, rest) = after_length.split_at_checked(length)?;
    Some(Element {
        whole: &der[..der.len() - rest.len()],
        content,
        rest,
    })
}
