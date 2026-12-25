//! Erreur de paramètre : l'`ArgumentException` du C#.

use std::fmt;

/// Phrase à montrer à l'opérateur ou à renvoyer dans un refus 400.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentError(pub String);

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ArgumentError {}
