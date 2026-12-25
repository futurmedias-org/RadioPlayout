//! Briques de synchronisation du chemin temps reel. Aucune n'a d'equivalent direct dans la version C#, qui s'appuie sur le ramasse-miettes
//! (objets publies par reference, jamais liberes sous les pieds du thread audio) et sur la convention « ce champ n'appartient qu'au RT ».
//! Ici la convention est verifiee : [`RtExclusive`] refuse un second proprietaire, [`RtCell`] ne libere un objet publie que hors du RT.

mod atomics;
mod rt_cell;
mod rt_exclusive;
mod threads;

pub(crate) use atomics::{AtomicF32, AtomicF64};
pub(crate) use rt_cell::RtCell;
pub(crate) use rt_exclusive::RtExclusive;
pub(crate) use threads::{PeriodicThread, ThreadPriority, TimerResolution, join_timeout, lock, spawn};
