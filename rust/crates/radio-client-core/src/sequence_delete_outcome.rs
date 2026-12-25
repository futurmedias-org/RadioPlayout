//! Suppression d'une séquence musicale sans réponse du serveur ([`Error::SequenceDeleteUnknown`](crate::Error::SequenceDeleteUnknown)). Porte de `SequenceDeleteOutcome.cs`.

pub const NO_ANSWER: &str = "Le serveur n'a pas répondu à temps.";
