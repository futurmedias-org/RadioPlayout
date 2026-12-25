//! Egalite avec la version C# : `tests/golden/` a ete ecrit par le vrai `Radio.Automation` (`rust/tools/reference-automation`) sur des entrees tirees au sort. Chaque section refait
//! ici les memes tirages, dans le meme ordre, et compare ligne par ligne, au caractere pres.
//!
//! Tolerances, seulement dans les rejeux du moteur (`engine`, `restart`) : les instants (« @ms ») dependent d'un horodatage reel du thread audio, les niveaux (« ~ ») de la
//! bibliotheque mathematique.

#[macro_use]
#[path = "../common/mod.rs"]
mod common;

mod actions;
mod console;
mod draws;
mod engine;
mod files;
mod lines;
mod pure;
