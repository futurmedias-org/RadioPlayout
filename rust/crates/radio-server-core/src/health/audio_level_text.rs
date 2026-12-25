//! Porte de `Health/AudioLevelText.cs`.

/// En dessous, plus rien n'est audible ni utile a chiffrer.
const INAUDIBLE: f64 = -120.0;

/// Un niveau du bus d'antenne pour un humain. Une station muette mesure moins l'infini : jamais « -Infinity dBFS » dans un texte.
pub fn describe_level(level_dbfs: f64) -> String {
    if !level_dbfs.is_finite() || level_dbfs <= INAUDIBLE {
        return "aucun son en ce moment".to_owned();
    }
    format!("{} dBFS", level_dbfs.round_ties_even() as i64)
}
