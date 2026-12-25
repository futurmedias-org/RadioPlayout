//! Egalite avec la version C# : `tests/golden/` a ete ecrit par le vrai `Radio.Server.Encoders` (`rust/tools/reference-encoders`) avec exactement
//! les appels rejoues ici, une valeur par ligne. Les textes se comparent au caractere pres.
//!
//! Tolerances. Les entrees sont calculees en entiers ou par les memes fonctions ; il ne reste que la bibliotheque mathematique (`sin`, `exp`,
//! `pow`, `tanh`), dont le dernier bit depend du systeme : [`SAMPLE`] pour les echantillons, [`MEASURE`] pour les mesures. `--nocapture` affiche
//! l'ecart reel.

#[path = "../common/mod.rs"]
mod common;

mod airchecks;
mod lines;
mod now_playing;
mod processing;
mod text;
mod wire;

/// Ecart admis sur un echantillon (-126 dBFS).
const SAMPLE: f64 = 5e-7;
/// Ecart relatif admis sur une mesure.
const MEASURE: f64 = 1e-6;
