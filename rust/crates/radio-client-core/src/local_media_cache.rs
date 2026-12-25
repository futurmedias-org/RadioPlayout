//! Cache local des prochains éléments de la playlist. Porte de `LocalMediaCache.cs`.

use std::fs::{self, FileTimes, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use radio_contracts::text;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

use crate::error::Result;
use crate::files;
use crate::runtime::blocking;
use crate::shared_work::SharedWork;

const COPY_BLOCK: usize = 1 << 20;

/// Copie depuis le partage (SMB) vers un dossier local, éviction LRU par taille plafonnée. Une coupure réseau de quelques minutes ne s'entend pas.
#[derive(Debug)]
pub struct LocalMediaCache {
    dir: PathBuf,
    max_bytes: i64,
    copy_gate: std::sync::Arc<Semaphore>,
    in_flight: SharedWork<String, PathBuf>,
}

impl LocalMediaCache {
    /// Crée le dossier.
    pub fn new(directory: impl Into<PathBuf>, max_bytes: i64) -> io::Result<Self> {
        let dir = directory.into();
        fs::create_dir_all(&dir)?;
        Ok(LocalMediaCache {
            dir,
            max_bytes,
            copy_gate: std::sync::Arc::new(Semaphore::new(2)),
            in_flight: SharedWork::default(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.dir
    }

    pub fn max_bytes(&self) -> i64 {
        self.max_bytes
    }

    pub fn current_bytes(&self) -> i64 {
        files_in(&self.dir).iter().map(|f| f.len as i64).sum()
    }

    pub fn count(&self) -> usize {
        files_in(&self.dir).len()
    }

    pub fn local_path_for(&self, source_path: &str) -> PathBuf {
        let hash = Sha256::digest(files::lower(source_path));
        let key: String = hash[..16].iter().map(|b| format!("{b:02X}")).collect();
        self.dir.join(key + files::extension(source_path))
    }

    pub fn is_cached(&self, source_path: &str) -> bool {
        self.local_path_for(source_path).is_file()
    }

    /// Rend le chemin local (copie si besoin). Source injoignable et déjà en cache : sert le cache. Plusieurs demandes du même fichier partagent une copie ; elle s'arrête quand plus personne ne
    /// l'attend (tous les futurs lâchés).
    pub async fn ensure(&self, source_path: &str) -> Result<PathBuf> {
        let (source, local) = (source_path.to_owned(), self.local_path_for(source_path));
        let (dir, max_bytes, gate) = (self.dir.clone(), self.max_bytes, std::sync::Arc::clone(&self.copy_gate));
        self.in_flight
            .run(text::upper(source_path), move || copy(source, local, dir, max_bytes, gate))
            .await
    }

    /// Précharge les `count` premiers chemins (erreurs ignorées : le lecteur retombera sur le chemin d'origine) ; rend le nombre de fichiers prêts.
    pub async fn prefetch(&self, source_paths: impl IntoIterator<Item = String>, count: usize) -> usize {
        let mut ok = 0;
        for path in source_paths.into_iter().take(count) {
            match self.ensure(&path).await {
                Ok(_) => ok += 1,
                Err(e) => tracing::warn!("Précharge impossible : {path} ({e})"),
            }
        }
        ok
    }

    /// LRU : supprime les fichiers les moins récemment utilisés au-delà du plafond.
    pub fn evict(&self) {
        evict(&self.dir, self.max_bytes, None);
    }
}

async fn copy(source: String, local: PathBuf, dir: PathBuf, max_bytes: i64, gate: std::sync::Arc<Semaphore>) -> Result<PathBuf> {
    let (from, to) = (PathBuf::from(&source), local.clone());
    if blocking(move || is_up_to_date(&from, &to)).await {
        return Ok(local);
    }
    let _permit = gate.acquire().await;
    let tmp = files::with_suffix(&local, ".part");
    // Par blocs : lâcher le futur arrête la copie au bloc en cours.
    let created = tmp.clone();
    let mut open = blocking(move || io::Result::Ok((fs::File::open(source)?, fs::File::create(created)?))).await?;
    let mut buffer = vec![0u8; COPY_BLOCK];
    loop {
        let (files, block, copied) = blocking(move || {
            let copied = copy_block(&mut open, &mut buffer);
            (open, buffer, copied)
        })
        .await;
        (open, buffer) = (files, block);
        if copied? == 0 {
            break;
        }
    }
    drop(open);
    blocking(move || {
        fs::rename(&tmp, &local)?;
        touch(&local, true);
        // Un fichier plus grand que le plafond reste : son chemin est rendu à l'appelant.
        evict(&dir, max_bytes, Some(&local));
        Ok(local)
    })
    .await
}

fn copy_block((from, to): &mut (fs::File, fs::File), buffer: &mut [u8]) -> io::Result<usize> {
    use io::{Read, Write};
    loop {
        match from.read(buffer) {
            Ok(n) => return to.write_all(&buffer[..n]).map(|()| n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// La copie sert encore : même taille que la source et pas plus vieille qu'elle (2 s de tolérance), ou source injoignable.
fn is_up_to_date(source: &Path, local: &Path) -> bool {
    let Some(copy) = file_info(local) else { return false };
    let fresh = file_info(source).is_none_or(|s| s.len == copy.len && s.modified <= copy.modified + Duration::from_secs(2));
    if fresh {
        touch(local, false);
    }
    fresh
}

struct FileInfo {
    path: PathBuf,
    len: u64,
    modified: SystemTime,
    accessed: SystemTime,
}

fn file_info(path: &Path) -> Option<FileInfo> {
    let meta = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
    let modified = meta.modified().ok()?;
    Some(FileInfo {
        path: path.to_path_buf(),
        len: meta.len(),
        modified,
        accessed: meta.accessed().unwrap_or(modified),
    })
}

fn files_in(dir: &Path) -> Vec<FileInfo> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter_map(|e| file_info(&e.path())).collect()
}

/// Date d'utilisation (et d'écriture après une copie) : maintenant. Sans effet si le système refuse, la copie reste bonne.
fn touch(path: &Path, written: bool) {
    let now = SystemTime::now();
    let mut times = FileTimes::new().set_accessed(now);
    if written {
        times = times.set_modified(now);
    }
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        // Les seules dates : un fichier en cours de lecture les accepte, alors qu'une ouverture en écriture serait refusée.
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        options.access_mode(FILE_WRITE_ATTRIBUTES);
    }
    #[cfg(not(windows))]
    options.read(true);
    if let Err(e) = options.open(path).and_then(|f| f.set_times(times)) {
        tracing::debug!("Cache : date non écrite : {e}");
    }
}

fn evict(dir: &Path, max_bytes: i64, keep: Option<&Path>) {
    let mut cached = files_in(dir);
    cached.retain(|f| !f.path.to_string_lossy().ends_with(".part"));
    cached.sort_by_key(|f| f.accessed);
    let mut total: i64 = cached.iter().map(|f| f.len as i64).sum();
    for file in cached.iter().filter(|f| Some(f.path.as_path()) != keep) {
        if total <= max_bytes {
            break;
        }
        // En cours de lecture : on garde, et sa place compte toujours.
        if fs::remove_file(&file.path).is_ok() {
            total -= file.len as i64;
        }
    }
}
