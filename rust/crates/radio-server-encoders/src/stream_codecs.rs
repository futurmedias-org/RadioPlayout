//! Noms des codecs en ligne de commande (mp3, aac, opus, flac), insensibles a la casse ; un nombre n'est pas accepte.

use radio_contracts::{ArgumentError, StreamCodec};

pub const NAMES: &str = "mp3, aac, opus ou flac";

/// Analyse « mp3 » / « Flac »… ; sinon, une erreur avec la liste des valeurs admises.
pub fn parse(text: Option<&str>) -> Result<StreamCodec, ArgumentError> {
    try_parse(text).ok_or_else(|| ArgumentError(format!("Codec inconnu : « {} » ({NAMES}).", text.unwrap_or_default())))
}

/// Comme `Enum.TryParse`, une liste (« mp3,aac ») se combine et « +1 » se lit comme un nombre.
pub fn try_parse(text: Option<&str>) -> Option<StreamCodec> {
    let text = text.unwrap_or_default().trim();
    if text.is_empty() || text.starts_with(|c: char| c == '-' || c.is_numeric()) {
        return None;
    }
    let value = match text.strip_prefix('+') {
        Some(number) => number.parse().ok()?,
        None => text
            .split(',')
            .map(|name| {
                let name = name.trim();
                StreamCodec::ALL
                    .iter()
                    .find(|c| c.name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
            })
            .try_fold(0, |all, codec| Some(all | codec?.value()))?,
    };
    StreamCodec::ALL.iter().copied().find(|c| c.value() == value)
}
