//! Petits outils communs : horloge, base64url, tirage au sort.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::alphabet::URL_SAFE;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use base64::engine::{DecodePaddingMode, Engine};
use radio_contracts::DateTime;
use ring::rand::{SecureRandom, SystemRandom};

/// Horloge d'un service, remplacee dans les tests.
pub type Clock = Arc<dyn Fn() -> DateTime + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(DateTime::utc_now)
}

/// Verrou court, jamais tenu pendant une attente ; une panique d'un autre fil n'y laisse rien d'incoherent.
#[derive(Default)]
pub(crate) struct Lock<T>(Mutex<T>);

impl<T> Lock<T> {
    pub fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    pub fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Octets tires au sort par le systeme.
pub(crate) fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // Sans hasard, aucun secret ne peut etre cree : s'arreter vaut mieux que d'en rendre un previsible.
    SystemRandom::new().fill(&mut bytes).expect("generateur aleatoire du systeme");
    bytes
}

pub(crate) fn to_base64url(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Lecture d'un base64url sans exiger que les derniers bits soient nuls, comme `Convert.FromBase64String`.
pub(crate) fn from_base64url(text: &str) -> Option<Vec<u8>> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &URL_SAFE,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    LENIENT.decode(text).ok()
}

pub(crate) fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Egalite a temps constant ; les longueurs, elles, ne sont pas secretes.
pub(crate) fn fixed_time_equals(a: &[u8], b: &[u8]) -> bool {
    #[allow(deprecated)]
    ring::constant_time::verify_slices_are_equal(a, b).is_ok()
}

/// Texte venu d'un client, sur une ligne : il n'ajoute pas de fausse ligne au journal du serveur.
pub(crate) fn one_line(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// Secondes Unix d'un instant UTC.
pub(crate) fn unix_seconds(at: DateTime) -> i64 {
    at.to_utc().timestamp()
}

pub(crate) fn from_unix_seconds(seconds: i64) -> Option<DateTime> {
    chrono::DateTime::from_timestamp(seconds, 0).map(DateTime::from)
}

/// `WebUtility.HtmlEncode`.
pub(crate) fn html_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '\u{a0}'..='\u{ff}' | '\u{10000}'.. => out.push_str(&format!("&#{};", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}
