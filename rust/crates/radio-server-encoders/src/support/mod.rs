//! Ce que la version C# prenait dans .NET : evenements, threads, processus, textes d'erreur, decoupage d'une ligne de commande.

mod byte_queue;
mod event;
mod process;
mod text;
mod threads;

pub(crate) use byte_queue::ByteQueue;
pub(crate) use event::Event;
pub(crate) use process::{ManagedProcess, exit_code, kill_tree, prepare, start_error};
pub(crate) use text::{
    ascii, basic, file_message, full_path, io_message, latin1, lookup_message, read_lines, round1, split_arguments, unescape_data,
    url_encode, with_path,
};
pub(crate) use threads::{AtomicF64, Worker, lock, spawn_blocking};
