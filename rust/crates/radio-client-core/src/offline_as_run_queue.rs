//! File d'as-run durable côté client (JSON Lines). Porte de `OfflineAsRunQueue.cs`.

use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use radio_contracts::AsRunDto;

use crate::error::Result;
use crate::files::{self, lock};
use crate::journal;

/// En studio local sans serveur, les passages sont journalisés ici et poussés au retour du lien. Idempotent grâce à `client_key` (dédupliqué côté serveur). Les méthodes écrivent sur place.
#[derive(Debug)]
pub struct OfflineAsRunQueue {
    file: Mutex<PathBuf>,
}

impl OfflineAsRunQueue {
    pub fn new(file: impl Into<PathBuf>) -> io::Result<Self> {
        let file = file.into();
        files::create_parent(&file)?;
        Ok(OfflineAsRunQueue { file: Mutex::new(file) })
    }

    pub fn enqueue(&self, item: &AsRunDto) -> Result<()> {
        journal::append(&lock(&self.file), item)
    }

    pub fn pending(&self) -> Result<Vec<AsRunDto>> {
        Ok(journal::read(&lock(&self.file))?)
    }

    pub fn count(&self) -> usize {
        self.pending().map_or(0, |p| p.len())
    }

    /// Retire les entrées acquittées par le serveur.
    pub fn ack<S: AsRef<str>>(&self, client_keys: &[S]) -> Result<()> {
        let acked: HashSet<&str> = client_keys.iter().map(AsRef::as_ref).collect();
        let file = lock(&self.file);
        let mut remaining: Vec<AsRunDto> = journal::read(&file)?;
        remaining.retain(|p| !acked.contains(p.client_key.as_str()));
        journal::rewrite(&file, &remaining)
    }
}
