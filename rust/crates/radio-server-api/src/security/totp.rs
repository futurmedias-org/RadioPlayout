//! Porte de `Security/Totp.cs`.
//!
//! L'algorithme, sans etat ni base (ADR-0056) : RFC 6238 avec SHA-1, pas de 30 s, 6 chiffres, tolerance d'un pas de chaque cote ; base32 (RFC 4648) pour la
//! cle a recopier ; adresse otpauth:// et matrice du QR code. SHA-1 parce que c'est ce que comprennent toutes les applis, et que HMAC-SHA-1 reste sur ici.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use qrcodegen::{QrCode, QrCodeEcc, QrSegment};
use radio_contracts::{DateTime, text, totp_guide};
use ring::hmac;

use crate::support::{fixed_time_equals, random, unix_seconds};

pub const DIGITS: usize = 6;
pub const PERIOD_SECONDS: i64 = 30;
/// Tolerance : le pas courant, le precedent et le suivant (telephone ou serveur un peu decales).
pub const WINDOW_STEPS: i64 = 1;
/// 160 bits, la taille conseillee par la RFC 4226 pour HMAC-SHA-1.
pub const SECRET_BYTES: usize = 20;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
/// `Uri.EscapeDataString` : tout sauf les caracteres libres de la RFC 3986.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub fn new_secret() -> [u8; SECRET_BYTES] {
    random()
}

pub fn step_at(utc: DateTime) -> i64 {
    unix_seconds(utc) / PERIOD_SECONDS
}

/// Code du pas (RFC 4226, troncature dynamique), complete a gauche par des zeros.
pub fn code(secret: &[u8], step: i64) -> String {
    code_of(secret, step, DIGITS)
}

pub fn code_of(secret: &[u8], step: i64, digits: usize) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = hmac::sign(&key, &step.to_be_bytes());
    let mac = tag.as_ref();
    let offset = usize::from(mac[mac.len() - 1] & 0x0F);
    let word: [u8; 4] = mac[offset..offset + 4].try_into().expect("quatre octets");
    let value = (u32::from_be_bytes(word) & 0x7FFF_FFFF) % 10u32.pow(digits as u32);
    format!("{value:0digits$}")
}

/// Pas auquel ce code correspond dans la fenetre autour de `utc`, le plus recent s'il y en a plusieurs. Tous les pas sont compares, a temps constant : le
/// temps de reponse ne dit ni si le code est presque bon, ni lequel a correspondu.
pub fn match_step(secret: &[u8], given: &str, utc: DateTime) -> Option<i64> {
    if given.len() != DIGITS || !given.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let now = step_at(utc);
    let mut matched = None;
    for step in now - WINDOW_STEPS..=now + WINDOW_STEPS {
        if fixed_time_equals(given.as_bytes(), code(secret, step).as_bytes()) {
            matched = Some(step);
        }
    }
    matched
}

/// Base32 de la RFC 4648, sans bourrage : ce que les applis attendent.
pub fn to_base32(data: &[u8]) -> String {
    let mut text = String::with_capacity((data.len() * 8).div_ceil(5));
    for group in data.chunks(5) {
        let word = group.iter().fold(0u64, |word, b| word << 8 | u64::from(*b)) << (40 - 8 * group.len());
        for i in 0..(group.len() * 8).div_ceil(5) {
            text.push(char::from(BASE32[(word >> (35 - 5 * i)) as usize & 31]));
        }
    }
    text
}

/// `None` : base32 illisible. Bourrage, espaces et tirets sont ignores.
pub fn from_base32(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0u32, 0);
    for c in text.chars().filter(|c| !matches!(c, '=' | ' ' | '-')) {
        let value = BASE32.iter().position(|a| char::from(*a) == c.to_ascii_uppercase())?;
        buffer = buffer << 5 | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(bytes)
}

/// Adresse que scanne l'appli. SHA-1, 6 chiffres et 30 s sont les valeurs par defaut de ce format : les taire donne un QR code plus petit, donc des
/// modules plus gros, plus faciles a viser.
pub fn otp_auth_uri(account: &str, secret_base32: &str) -> String {
    let issuer = utf8_percent_encode(totp_guide::ISSUER, ESCAPED);
    let account = utf8_percent_encode(account, ESCAPED);
    format!("otpauth://totp/{issuer}:{account}?secret={secret_base32}&issuer={issuer}")
}

/// Cle groupee par quatre, plus facile a recopier : les applis ignorent les espaces.
pub fn group_key(base32: &str) -> String {
    group(base32, ' ')
}

/// Matrice du QR code d'un texte : une chaine par ligne, « 1 » pour un module sombre, sans la marge blanche (a poser au dessin). Correction d'erreur M : le
/// code reste lisible sur un ecran qui brille, sans grossir assez pour gener la visee. `None` : texte trop long pour un QR code.
pub fn qr_rows(text: &str) -> Option<Vec<String>> {
    let segments = QrSegment::make_segments(text);
    let code = QrCode::encode_segments_advanced(
        &segments,
        QrCodeEcc::Medium,
        qrcodegen::Version::MIN,
        qrcodegen::Version::MAX,
        None,
        false,
    )
    .ok()?;
    let size = code.size();
    Some(
        (0..size)
            .map(|y| (0..size).map(|x| if code.get_module(x, y) { '1' } else { '0' }).collect())
            .collect(),
    )
}

/// Codes de secours (ADR-0056) : dix codes de 16 caracteres, soit 80 bits tires au sort. A cette longueur une recherche exhaustive d'une empreinte est hors de
/// portee : un hachage rapide suffit, et evite que chaque essai coute dix PBKDF2 a un serveur d'antenne. Alphabet base32 de Crockford, saisie tolerante.
pub mod recovery_codes {
    use sha2::{Digest, Sha256};

    use super::{group, text};
    use crate::support::{hex_upper, random};

    pub const COUNT: usize = 10;
    const LENGTH: usize = 16;
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

    /// « 7KQ2-M9XA-4TPF-H3ZC » : 256 est multiple de 32, le tirage n'est pas biaise.
    pub fn new() -> Vec<String> {
        let code = || {
            let chars: String = random::<LENGTH>()
                .iter()
                .map(|b| char::from(ALPHABET[usize::from(b % 32)]))
                .collect();
            group(&chars, '-')
        };
        (0..COUNT).map(|_| code()).collect()
    }

    /// Saisie ramenee a sa forme canonique : sans espaces ni tirets, majuscules, O lu 0, I et L lus 1 (le papier ne fait pas la difference).
    pub fn normalize(input: &str) -> String {
        input
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '\u{A0}' | '\t'))
            .map(|c| match text::upper_char(c) {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            })
            .collect()
    }

    pub fn looks_like_recovery_code(normalized: &str) -> bool {
        normalized.len() == LENGTH && normalized.bytes().all(|b| ALPHABET.contains(&b))
    }

    pub fn hash(user_id: i32, normalized: &str) -> String {
        hex_upper(&Sha256::digest(format!("{user_id}|{normalized}")))
    }
}

/// Texte ASCII coupe par quatre.
fn group(text: &str, separator: char) -> String {
    let mut result = String::with_capacity(text.len() * 5 / 4);
    for (i, c) in text.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            result.push(separator);
        }
        result.push(c);
    }
    result
}
