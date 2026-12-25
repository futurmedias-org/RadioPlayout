//! Journaux en lignes JSON du poste (voice tracks déposés, historique de diffusion hors ligne). Pas de fichier équivalent dans `src/` : les deux journaux du C# font la même chose.

use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use radio_contracts::json;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::files;

/// Ajoute une ligne. Si une coupure a laissé la dernière ligne sans fin, la nouvelle commence la sienne : sinon elle se collerait à la ligne tronquée et serait perdue avec elle.
pub(crate) fn append<T: Serialize>(path: &Path, item: &T) -> crate::Result<()> {
    let mut line = json::to_vec(item)?;
    line.push(b'\n');
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
    if file.seek(SeekFrom::End(0))? > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            line.insert(0, b'\n');
        }
    }
    // Une seule écriture : la ligne entière, ou rien.
    file.write_all(&line)?;
    Ok(())
}

/// Les lignes lisibles ; une ligne tronquée (coupure pendant l'écriture) est ignorée. Fichier absent : aucune.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Vec<T>> {
    let lines = match files::read_all_lines(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        lines => lines?,
    };
    Ok(lines.iter().filter_map(|line| json::from_str(line).ok()).collect())
}

/// Réécrit le journal avec ces seules lignes.
pub(crate) fn rewrite<T: Serialize>(path: &Path, items: &[T]) -> crate::Result<()> {
    let newline: &[u8] = if cfg!(windows) { b"\r\n" } else { b"\n" };
    let mut content = Vec::new();
    for item in items {
        content.extend(json::to_vec(item)?);
        content.extend(newline);
    }
    files::write_atomic(path, &content)?;
    Ok(())
}
