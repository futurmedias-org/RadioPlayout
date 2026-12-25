//! Signature AWS version 4 d'une requete S3 : ce que la bibliotheque AWSSDK.S3 fait dans la version C#.

use std::fmt::Write;

use radio_contracts::DateTime;
use ring::hmac;
use sha2::{Digest, Sha256};

use crate::support::hex;

/// Corps non lu pour signer : sur https, le canal protege deja le contenu.
pub const UNSIGNED_PAYLOAD: &str = "UNSIGNED-PAYLOAD";

/// Celui qui signe ; la cle secrete n'en sort pas.
#[derive(Clone)]
pub struct Signer {
    access_key: String,
    secret_key: String,
    region: String,
}

impl Signer {
    pub fn new(access_key: &str, secret_key: &str, region: &str) -> Self {
        Signer {
            access_key: access_key.to_owned(),
            secret_key: secret_key.to_owned(),
            region: region.to_owned(),
        }
    }

    /// Valeur de l'en-tete `Authorization`. `path` est deja encode ; `query` et `headers` sont en clair, ceux-ci en minuscules, tous signes ;
    /// `payload` est l'empreinte annoncee du corps.
    pub fn authorization(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        payload: &str,
        at: DateTime,
    ) -> String {
        let mut headers = headers.to_vec();
        headers.sort();
        let signed: Vec<&str> = headers.iter().map(|(name, _)| *name).collect();
        let signed = signed.join(";");
        let mut request = format!("{method}\n{path}\n{}\n", canonical_query(query));
        for (name, value) in headers {
            writeln!(request, "{name}:{}", value.trim()).expect("texte");
        }
        write!(request, "\n{signed}\n{payload}").expect("texte");

        let day = at.naive().format("%Y%m%d").to_string();
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
            amz_date(at),
            hex(&Sha256::digest(request.as_bytes()))
        );
        let mut key = format!("AWS4{}", self.secret_key).into_bytes();
        for part in [day.as_str(), &self.region, "s3", "aws4_request"] {
            key = hmac_sha256(&key, part);
        }
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={}",
            self.access_key,
            hex(&hmac_sha256(&key, &to_sign))
        )
    }
}

fn hmac_sha256(key: &[u8], text: &str) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), text.as_bytes())
        .as_ref()
        .to_vec()
}

/// En-tete `x-amz-date`.
pub(super) fn amz_date(at: DateTime) -> String {
    at.naive().format("%Y%m%dT%H%M%SZ").to_string()
}

/// Parametres encodes et tries, tels qu'ils sont signes (un parametre sans valeur garde son « = »).
fn canonical_query(query: &[(&str, &str)]) -> String {
    let mut pairs: Vec<String> = query
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name, false), encode(value, false)))
        .collect();
    pairs.sort();
    pairs.join("&")
}

/// Parametres de l'adresse, dans leur ordre. « ?uploads » et non « ?uploads= » : tous les services comprennent la premiere forme.
pub(super) fn query_string(query: &[(&str, &str)]) -> String {
    let pair = |(name, value): &(&str, &str)| match value.is_empty() && *name == "uploads" {
        true => encode(name, false),
        false => format!("{}={}", encode(name, false), encode(value, false)),
    };
    query.iter().map(pair).collect::<Vec<_>>().join("&")
}

/// RFC 3986 ; `slashes` : la barre oblique d'une cle reste.
pub(super) fn encode(text: &str, slashes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') || (slashes && b == b'/') {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").expect("texte");
        }
    }
    out
}
