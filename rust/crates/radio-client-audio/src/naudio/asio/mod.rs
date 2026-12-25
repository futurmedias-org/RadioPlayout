//! ASIO : le pilote est un objet COM dont l'identifiant de classe sert aussi d'identifiant d'interface. Ses fonctions, ses structures et ses
//! constantes sont decrites ici a partir de NAudio ; aucun fichier du SDK de Steinberg n'est utilise.

mod asio_driver;
mod asio_out;
mod callbacks;
mod sample_type;

pub(crate) use asio_driver::AsioDriver;
#[cfg(test)]
pub(crate) use asio_driver::{BufferInfo, Callbacks, ChannelInfo, VTable};
pub(crate) use asio_out::{AsioOut, AsioPlayer};
#[cfg(test)]
pub(crate) use callbacks::MAX_OUTPUTS;
#[cfg(test)]
pub(crate) use sample_type::{ChannelKind, write_channel};
