//! `StartsWith` et `EndsWith` en SQL : une valeur dans un motif LIKE, ses jokers pris pour des caracteres ordinaires.

/// A ecrire apres le motif. Le point d'exclamation evite la barre oblique inverse, que MariaDB et SQLite ne lisent pas pareil dans un texte.
pub(crate) const ESCAPE: &str = "ESCAPE '!'";

pub(crate) fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '%' | '_' | '!') {
            out.push('!');
        }
        out.push(c);
    }
    out
}
