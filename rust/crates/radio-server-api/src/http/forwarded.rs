//! En-tetes X-Forwarded-For et X-Forwarded-Proto, crus des seuls mandataires declares (RADIO_TRUSTED_PROXIES, ADR-0042).

use std::net::{IpAddr, SocketAddr};

use axum::http::HeaderMap;

use crate::error::{ApiError, Result};

/// Mandataires de confiance : adresses et reseaux.
#[derive(Clone, Debug, Default)]
pub struct TrustedProxies(Vec<Network>);

#[derive(Clone, Copy, Debug)]
struct Network {
    prefix: IpAddr,
    length: u8,
}

impl Network {
    fn contains(&self, address: IpAddr) -> bool {
        match (self.prefix, address) {
            (IpAddr::V4(p), IpAddr::V4(a)) => same_bits(&p.octets(), &a.octets(), self.length),
            (IpAddr::V6(p), IpAddr::V6(a)) => same_bits(&p.octets(), &a.octets(), self.length),
            _ => false,
        }
    }
}

fn same_bits(a: &[u8], b: &[u8], length: u8) -> bool {
    let (whole, rest) = (usize::from(length / 8), length % 8);
    a[..whole] == b[..whole] && (rest == 0 || (a[whole] ^ b[whole]) >> (8 - rest) == 0)
}

impl TrustedProxies {
    /// Liste « a.b.c.d,10.0.0.0/8,… » ; `None` si elle est vide. Une entree illisible arrete le demarrage : un mandataire mal declare ne doit pas passer
    /// inapercu.
    pub fn parse(list: Option<&str>) -> Result<Option<Self>> {
        let list = list.unwrap_or_default();
        if list.trim().is_empty() {
            return Ok(None);
        }
        let mut networks = Vec::new();
        for raw in list.split(',').map(str::trim).filter(|r| !r.is_empty()) {
            let network = match raw.split_once('/') {
                None => raw.parse().ok().map(|prefix: IpAddr| Network {
                    prefix,
                    length: if prefix.is_ipv4() { 32 } else { 128 },
                }),
                Some((prefix, length)) => prefix
                    .parse()
                    .ok()
                    .zip(
                        Some(length)
                            .filter(|l| l.bytes().all(|b| b.is_ascii_digit()))
                            .and_then(|l| l.parse().ok()),
                    )
                    .map(|(prefix, length): (IpAddr, u8)| Network { prefix, length })
                    .filter(|n| n.length <= if n.prefix.is_ipv4() { 32 } else { 128 }),
            };
            networks.push(network.ok_or_else(|| {
                ApiError::argument(if raw.contains('/') {
                    format!("RADIO_TRUSTED_PROXIES : reseau illisible « {raw} » (attendu : 10.42.0.0/16)")
                } else {
                    format!("RADIO_TRUSTED_PROXIES : adresse illisible « {raw} »")
                })
            })?);
        }
        Ok(Some(Self(networks)))
    }

    fn trusts(&self, address: IpAddr) -> bool {
        self.0.iter().any(|n| n.contains(address) || n.contains(address.to_canonical()))
    }

    /// Adresse et chiffrement du poste vus par le mandataire : un seul mandataire est cru, le dernier de la chaine.
    pub fn apply(&self, headers: &HeaderMap, remote: IpAddr, https: bool) -> (IpAddr, bool) {
        if !self.trusts(remote) {
            return (remote, https);
        }
        let mut seen = (remote, https);
        if let Some(last) = last_value(headers, "x-forwarded-for") {
            match parse_address(&last) {
                Some(address) => seen.0 = address,
                // Une adresse illisible : rien de ce que dit cet en-tete n'est repris.
                None => return seen,
            }
        }
        match last_value(headers, "x-forwarded-proto").as_deref() {
            Some("https") => seen.1 = true,
            Some("http") => seen.1 = false,
            _ => {}
        }
        seen
    }
}

/// Dernier element d'un en-tete a virgules, en minuscules.
fn last_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let value = headers.get_all(name).iter().next_back()?.to_str().ok()?;
    let last = value.rsplit(',').map(str::trim).find(|v| !v.is_empty())?;
    Some(last.trim_matches('"').to_ascii_lowercase())
}

/// Adresse, avec un port facultatif.
fn parse_address(text: &str) -> Option<IpAddr> {
    text.parse()
        .ok()
        .or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip()))
        .or_else(|| text.strip_prefix('[')?.strip_suffix(']')?.parse().ok())
}
