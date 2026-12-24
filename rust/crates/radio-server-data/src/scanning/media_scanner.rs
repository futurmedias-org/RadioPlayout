//! Scan d'une racine : enumeration, tags, empreinte de contenu, dedoublonnage, analyse R128 + cue points, ecriture en base par lots.
//!
//! Les analyses tournent en parallele (un FFmpeg par fichier), l'ecriture est serialisee sur un seul contexte. Une erreur sur un fichier n'arrete jamais
//! le scan.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf, is_separator};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use radio_audio::analysis::{AudioAnalysisResult, AudioAnalyzer};
use radio_audio::{AudioError, CancellationToken};
use radio_contracts::time::DateTimeKind;
use radio_contracts::{DateTime, sync_domains, text};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::tag_reader::{self, FileTags};
use crate::db_errors::DbError;
use crate::entities::{MediaItem, ScanRoot, ScanRun};
use crate::radio_db_context::{RadioDb, RadioDbContext, hash_path, hex, normalize_search_text};
use crate::sql::entity::Tracked;
use crate::sync_versions::{self, SyncBatch};
use crate::{list, params};

/// Extensions scannees par defaut.
pub const DEFAULT_EXTENSIONS: &[&str] = &[
    ".mp3", ".flac", ".wav", ".ogg", ".oga", ".opus", ".m4a", ".aac", ".mp4", ".wma", ".aiff", ".aif",
];

/// Fichiers en attente d'un ouvrier, ou de l'ecriture.
const QUEUE: usize = 256;
/// Fiches ecrites ensemble.
const BATCH: usize = 50;

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub analyze: bool,
    /// 0 = nombre de coeurs / 2.
    pub max_parallel_analysis: usize,
    pub mark_missing: bool,
    pub force_reanalyze: bool,
    /// `None` : [`DEFAULT_EXTENSIONS`].
    pub extensions: Option<Vec<String>>,
    /// Ne pas ecraser titre, artiste, album, annee, genre… d'un element deja en base (metadonnees curees, ex. import mAirList) ; l'analyse et le format
    /// sont quand meme mis a jour.
    pub keep_metadata: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            analyze: true,
            max_parallel_analysis: 0,
            mark_missing: true,
            force_reanalyze: false,
            extensions: None,
            keep_metadata: false,
        }
    }
}

/// Fichier a scanner : extension geree et nom qui ne commence pas par un point. Les « ._titre.mp3 » laisses par les Mac sur un partage (metadonnees
/// AppleDouble, pas de l'audio) faisaient echouer FFmpeg a chaque scan ; les partiels « .upload-… » d'un ajout en cours non plus.
pub fn is_scannable(path: &str, extensions: Option<&[String]>) -> bool {
    let name = path.rsplit(is_separator).next().unwrap_or_default();
    let Some(dot) = name.rfind('.').filter(|dot| *dot > 0 && !name.starts_with('.')) else {
        return false;
    };
    let extension = &name[dot..];
    match extensions {
        Some(known) => known.iter().any(|e| text::eq_ignore_case(e, extension)),
        None => DEFAULT_EXTENSIONS.iter().any(|e| text::eq_ignore_case(e, extension)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    pub seen: i32,
    pub added: i32,
    pub updated: i32,
    pub duplicates: i32,
    pub errors: i32,
    pub current_file: Option<String>,
}

/// Appele par les ouvriers, avant chaque fichier : il doit etre bref.
pub type ScanProgressCallback = Arc<dyn Fn(ScanProgress) + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// Arret demande (`OperationCanceledException`).
    #[error("Scan annule")]
    Canceled,
    #[error(transparent)]
    Db(#[from] DbError),
    #[error("{0}")]
    Io(#[from] io::Error),
}

#[derive(Default)]
struct Counters {
    seen: AtomicI32,
    added: AtomicI32,
    updated: AtomicI32,
    duplicates: AtomicI32,
    errors: AtomicI32,
}

impl Counters {
    fn progress(&self, file: &str) -> ScanProgress {
        let get = |c: &AtomicI32| c.load(Ordering::Relaxed);
        ScanProgress {
            seen: get(&self.seen),
            added: get(&self.added),
            updated: get(&self.updated),
            duplicates: get(&self.duplicates),
            errors: get(&self.errors),
            current_file: Some(file.to_owned()),
        }
    }
}

fn increment(counter: &AtomicI32) {
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Taille et date d'un fichier.
#[derive(Clone, Copy)]
struct FileState {
    size: i64,
    modified_at: DateTime,
}

impl FileState {
    fn read(path: &str) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        let modified = chrono::DateTime::<chrono::Utc>::from(metadata.modified()?).naive_utc();
        Ok(Self {
            size: metadata.len() as i64,
            modified_at: DateTime::new(modified, DateTimeKind::Utc),
        })
    }

    /// Meme taille, et date a moins de deux secondes pres.
    fn matches(&self, size: i64, modified_at: DateTime) -> bool {
        size == self.size && (modified_at.naive() - self.modified_at.naive()).abs() < chrono::TimeDelta::seconds(2)
    }
}

/// Etat connu d'un fichier de la racine.
struct Known {
    id: i64,
    size: i64,
    modified_at: DateTime,
    analyzed: bool,
}

struct Scanned {
    path: String,
    hash: String,
    file: FileState,
    tags: FileTags,
    content: String,
    analysis: Option<AudioAnalysisResult>,
}

/// Ce que partagent le parcours, les ouvriers et l'ecriture d'un scan.
struct Job {
    options: ScanOptions,
    analyzer: Option<Arc<AudioAnalyzer>>,
    known: HashMap<String, Known>,
    counters: Counters,
    progress: Option<ScanProgressCallback>,
    cancel: CancellationToken,
}

#[derive(Clone)]
pub struct MediaScanner {
    db: RadioDb,
    analyzer: Option<Arc<AudioAnalyzer>>,
}

impl MediaScanner {
    /// `analyzer` absent : tags seuls, sans sonie, marqueurs ni forme d'onde.
    pub fn new(db: RadioDb, analyzer: Option<Arc<AudioAnalyzer>>) -> Self {
        Self { db, analyzer }
    }

    /// Scanne une racine. Une panne en cours de route est notee dans le [`ScanRun`] rendu ; un arret demande est une erreur, et le passage reste sans fin
    /// en base.
    ///
    /// Synchronisation des postes (ADR-0048) : un scan entier incremente une seule fois la mediatheque (les lots de 50 ne comptent pas).
    pub async fn scan(
        &self,
        root: &ScanRoot,
        options: &ScanOptions,
        progress: Option<ScanProgressCallback>,
        cancel: &CancellationToken,
    ) -> Result<ScanRun, ScanError> {
        SyncBatch::run(&self.db, async {
            let mut run = ScanRun {
                station_id: root.station_id,
                scan_root_id: Some(root.id),
                ..Default::default()
            };
            let mut ctx = self.db.context();
            ctx.add(&mut run).await?;
            let mut job = Job {
                options: options.clone(),
                analyzer: self.analyzer.clone(),
                known: HashMap::new(),
                counters: Counters::default(),
                progress,
                cancel: cancel.clone(),
            };
            let counters = |job: &Job| {
                let get = |c: &AtomicI32| c.load(Ordering::Relaxed);
                (get(&job.counters.seen), get(&job.counters.errors))
            };
            let result = match self.known_files(root).await {
                Ok((known, foreign)) => {
                    job.known = known;
                    let job = Arc::new(job);
                    let result = self.scan_files(root, foreign, run.id, &job).await;
                    result.map_err(|error| (error, counters(&job)))
                }
                Err(error) => Err((error, counters(&job))),
            };
            match result {
                Ok(run) => Ok(run),
                Err((ScanError::Canceled, _)) => Err(ScanError::Canceled),
                Err((error, (seen, errors))) => {
                    tracing::error!("Scan en echec : {} : {error}", root.path);
                    let mut run = Tracked::new(run);
                    run.finished_at = Some(DateTime::utc_now());
                    run.errors = errors + 1;
                    run.notes = Some(error.to_string());
                    run.files_seen = seen;
                    ctx.update(&mut run).await?;
                    Ok(run.into_inner())
                }
            }
        })
        .await
    }

    /// Fichiers deja en base sous la racine, et racines des autres stations a sauter.
    ///
    /// Isolation des stations (ADR-0049) : les racines d'autres stations rangees sous celle-ci (dossier par station sous la mediatheque d'une station deja
    /// installee, /srv/audio/AUTRE sous /srv/audio) ne sont ni parcourues ni comptees comme manquantes.
    async fn known_files(&self, root: &ScanRoot) -> Result<(HashMap<String, Known>, Vec<String>), ScanError> {
        if !Path::new(&root.path).is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotFound, root.path.clone()).into());
        }
        let foreign = Self::foreign_roots_under(&self.db, root).await?;
        let prefix = normalize_dir(&root.path);
        let mut ctx = self.db.context();
        let rows = ctx
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND SUBSTR(`FilePath`, 1, ?) = ?",
                params![root.station_id, prefix.chars().count() as i64, &prefix],
            )
            .columns::<(i64, String, String, i64, DateTime, bool)>(
                "`Id`, `FilePathHash`, `FilePath`, `FileSize`, `FileModifiedAt`, `AnalyzedAt` IS NOT NULL",
            )
            .await?;
        let known = rows
            .into_iter()
            .filter(|(_, _, path, ..)| !Self::is_under_any(path, &foreign))
            .map(|(id, hash, _, size, modified_at, analyzed)| {
                (
                    hash,
                    Known {
                        id,
                        size,
                        modified_at,
                        analyzed,
                    },
                )
            })
            .collect();
        Ok((known, foreign))
    }

    async fn scan_files(&self, root: &ScanRoot, foreign: Vec<String>, run_id: i64, job: &Arc<Job>) -> Result<ScanRun, ScanError> {
        let (work_sender, work) = mpsc::channel::<String>(QUEUE);
        let (result_sender, results) = mpsc::channel::<Scanned>(QUEUE);

        // Producteur
        let producer = tokio::task::spawn_blocking({
            let (job, path, recursive) = (Arc::clone(job), root.path.clone(), root.recursive);
            move || produce(&job, &path, recursive, &foreign, &work_sender)
        });

        // Ouvriers : tags + empreinte + analyse
        let parallel = match job.options.max_parallel_analysis {
            0 => (std::thread::available_parallelism().map_or(1, |n| n.get()) / 2).max(1),
            n => n,
        };
        let work = Arc::new(Mutex::new(work));
        for _ in 0..parallel {
            let (job, work, results) = (Arc::clone(job), Arc::clone(&work), result_sender.clone());
            tokio::task::spawn_blocking(move || {
                loop {
                    let next = work.lock().unwrap_or_else(PoisonError::into_inner).blocking_recv();
                    let Some(path) = next.filter(|_| !job.cancel.is_canceled()) else {
                        return;
                    };
                    match catch_unwind(AssertUnwindSafe(|| examine(&job, &path))) {
                        Ok(Ok(Some(scanned))) => {
                            // L'ecriture s'est arretee : inutile de continuer.
                            if results.blocking_send(scanned).is_err() {
                                return;
                            }
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(error)) => {
                            increment(&job.counters.errors);
                            tracing::error!("Fichier ignore : {path} : {error}");
                        }
                        Err(_) => {
                            increment(&job.counters.errors);
                            tracing::error!("Fichier ignore : {path} : lecture interrompue");
                        }
                    }
                }
            });
        }
        drop((work, result_sender));

        // Ecrivain unique
        let mut ctx = self.db.context();
        write(&mut ctx, root, job, results).await?;
        let seen = producer.await.map_err(|_| io::Error::other("parcours interrompu"))?;
        if job.cancel.is_canceled() {
            return Err(ScanError::Canceled);
        }
        let seen = seen?;

        // Fichiers disparus sous cette racine
        let mut missing = 0;
        if job.options.mark_missing {
            let gone: Vec<i64> = job
                .known
                .iter()
                .filter(|(hash, _)| !seen.contains(*hash))
                .map(|(_, k)| k.id)
                .collect();
            for ids in gone.chunks(1000) {
                missing += ctx
                    .query::<MediaItem>()
                    .filter("`Id` IN ? AND `IsMissing` = ?", params![list(ids), false])
                    .update("`IsMissing` = ?, `UpdatedAt` = ?", params![true, DateTime::utc_now()])
                    .await? as i32;
            }
            if missing > 0 {
                sync_versions::mark_changed(&mut ctx, root.station_id, &[sync_domains::MEDIA]).await;
            }
        }

        let mut run = ctx
            .query::<ScanRun>()
            .filter("`Id` = ?", params![run_id])
            .tracked_first()
            .await?
            .ok_or(DbError::Concurrency)?;
        let counted = job.counters.progress("");
        run.finished_at = Some(DateTime::utc_now());
        (run.files_seen, run.added, run.updated) = (counted.seen, counted.added, counted.updated);
        (run.duplicates, run.errors, run.missing) = (counted.duplicates, counted.errors, missing);
        ctx.update(&mut run).await?;
        ctx.query::<ScanRoot>()
            .filter("`Id` = ?", params![root.id])
            .update("`LastScanAt` = ?", params![DateTime::utc_now()])
            .await?;
        Ok(run.into_inner())
    }

    /// (Re)scanne un seul fichier (surveillance, ajout depuis un poste). Retourne l'element, ou `None` si le fichier n'existe plus.
    ///
    /// Un fichier deja connu, inchange (taille et date) et deja analyse n'est pas relu : la surveillance qui repasse derriere un ajout depuis le poste
    /// (ADR-0035) ne remplace donc pas le titre, l'artiste ou le commentaire poses par l'operateur.
    pub async fn scan_file(
        &self,
        root: &ScanRoot,
        path: &str,
        analyze: bool,
        keep_metadata: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<MediaItem>, ScanError> {
        let mut ctx = self.db.context();
        let hash = hash_path(path);
        let found = ctx
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `FilePathHash` = ?", params![root.station_id, &hash])
            .tracked_first()
            .await?;
        if !Path::new(path).is_file() {
            if let Some(mut item) = found.filter(|i| !i.is_missing) {
                item.is_missing = true;
                item.updated_at = DateTime::utc_now();
                ctx.update(&mut item).await?;
            }
            return Ok(None);
        }
        let file = FileState::read(path)?;
        let analyzer = self.analyzer.clone().filter(|_| analyze);
        if let Some(item) = &found
            && !item.is_missing
            && file.matches(item.file_size, item.file_modified_at)
            && (item.analyzed_at.is_some() || analyzer.is_none())
        {
            return Ok(found.map(Tracked::into_inner));
        }
        let scanned = tokio::task::spawn_blocking({
            let (path, cancel) = (path.to_owned(), cancel.clone());
            move || {
                let tags = tag_reader::read(&path);
                let analysis = analyzer.and_then(|a| analysis(&a, &path, &cancel));
                Ok::<_, io::Error>(Scanned {
                    content: Self::content_hash(&path, file.size)?,
                    path,
                    hash,
                    file,
                    tags,
                    analysis,
                })
            }
        });
        let scanned = scanned.await.map_err(|_| io::Error::other("lecture interrompue"))??;
        if cancel.is_canceled() {
            return Err(ScanError::Canceled);
        }
        match found {
            Some(mut item) => {
                apply(&mut item, scanned, keep_metadata);
                ctx.update(&mut item).await?;
                Ok(Some(item.into_inner()))
            }
            None => {
                let mut item = new_item(root, scanned);
                ctx.add(&mut item).await?;
                Ok(Some(item))
            }
        }
    }

    /// Reporte une analyse (sonie, marqueurs automatiques, forme d'onde) sur l'element. Utilise par le scan et par l'analyse a la demande (editeur de cue).
    pub fn apply_analysis(item: &mut MediaItem, a: AudioAnalysisResult) {
        if a.duration_ms > 0 {
            item.duration_ms = a.duration_ms;
        }
        item.loudness_lufs = Some(a.integrated_lufs).filter(|v| v.is_finite());
        item.loudness_range_lu = Some(a.loudness_range_lu);
        item.true_peak_dbtp = Some(a.true_peak_dbtp).filter(|v| v.is_finite());
        item.replay_gain_db = Some(a.replay_gain_db);
        item.auto_cue_in_ms = Some(a.cues.cue_in_ms);
        item.auto_cue_out_ms = Some(a.cues.cue_out_ms);
        item.auto_segue_ms = a.cues.segue_ms;
        item.auto_outro_start_ms = a.cues.outro_start_ms;
        item.auto_fade_in_ms = a.cues.fade_in_end_ms;
        item.auto_hook_in_ms = a.cues.hook_in_ms;
        item.auto_hook_out_ms = a.cues.hook_out_ms;
        item.waveform_peaks = Some(a.waveform.peaks);
        item.waveform_ms_per_column = a.waveform.ms_per_column;
        item.analyzed_at = Some(DateTime::utc_now());
    }

    /// Empreinte rapide : taille + 256 Ko de debut + 256 Ko de fin (SHA-256). Suffisant pour detecter les copies.
    pub fn content_hash(path: &str, length: i64) -> io::Result<String> {
        const CHUNK: u64 = 256 * 1024;
        let mut sha = Sha256::new();
        sha.update(length.to_le_bytes());
        let mut file = File::open(path)?;
        let mut buffer = Vec::with_capacity(CHUNK as usize);
        file.by_ref().take(CHUNK).read_to_end(&mut buffer)?;
        sha.update(&buffer);
        if length > 2 * CHUNK as i64 {
            file.seek(SeekFrom::End(-(CHUNK as i64)))?;
            buffer.clear();
            file.take(CHUNK).read_to_end(&mut buffer)?;
            sha.update(&buffer);
        }
        Ok(hex(&sha.finalize()))
    }

    /// Racines de scan des autres stations rangees strictement sous `root` (dossiers absolus, termines par un separateur) : le scan et la surveillance de
    /// `root` les sautent (ADR-0049, un dossier par station sous une mediatheque partagee).
    pub async fn foreign_roots_under(db: &RadioDb, root: &ScanRoot) -> Result<Vec<String>, DbError> {
        let prefix = normalize_dir(&root.path);
        let paths = db
            .context()
            .query::<ScanRoot>()
            .filter("`StationId` <> ?", params![root.station_id])
            .columns::<String>("`Path`")
            .await?;
        let mut roots: Vec<String> = Vec::new();
        for path in paths.iter().map(|p| normalize_dir(p)) {
            if path.len() > prefix.len() && path_starts_with(&path, &prefix) && !roots.iter().any(|r| path_eq(r, &path)) {
                roots.push(path);
            }
        }
        Ok(roots)
    }

    /// Vrai si `path` est sous l'un des dossiers (termines par un separateur) de `directories`.
    pub fn is_under_any(path: &str, directories: &[String]) -> bool {
        if directories.is_empty() {
            return false;
        }
        let full = full_path(path);
        directories
            .iter()
            .any(|d| path_starts_with(&full, d) || path_eq(&format!("{full}{MAIN_SEPARATOR}"), d))
    }
}

// ------------------------------------------------------------------ parcours

/// Donne les fichiers a scanner aux ouvriers et rend les empreintes de leurs chemins.
fn produce(job: &Job, root: &str, recursive: bool, foreign: &[String], work: &mpsc::Sender<String>) -> io::Result<HashSet<String>> {
    let mut seen = HashSet::new();
    walk(Path::new(root), recursive, foreign, &mut |path| {
        if job.cancel.is_canceled() {
            return false;
        }
        if !is_scannable(&path, job.options.extensions.as_deref()) {
            return true;
        }
        increment(&job.counters.seen);
        seen.insert(hash_path(&path));
        work.blocking_send(path).is_ok()
    })?;
    Ok(seen)
}

/// Fichiers d'un dossier, un dossier a la fois, sans les sous-dossiers exclus (racines d'autres stations). `found` rend faux pour arreter.
pub(super) fn walk(root: &Path, recursive: bool, excluded: &[String], found: &mut dyn FnMut(String) -> bool) -> io::Result<()> {
    let mut pending = VecDeque::from([root.to_path_buf()]);
    while let Some(directory) = pending.pop_front() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            // Un lien vers un dossier se parcourt, comme en C#.
            let text = path.to_string_lossy().into_owned();
            if path.is_dir() {
                if recursive && !excluded.iter().any(|x| path_eq(&normalize_dir(&text), x)) {
                    pending.push_back(path);
                }
            } else if !found(text) {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// Tags, empreinte et analyse d'un fichier ; `None` : inchange depuis le dernier scan.
fn examine(job: &Job, path: &str) -> io::Result<Option<Scanned>> {
    if let Some(progress) = &job.progress {
        progress(job.counters.progress(path));
    }
    let file = FileState::read(path)?;
    let hash = hash_path(path);
    let known = job.known.get(&hash);
    let unchanged = known.is_some_and(|k| file.matches(k.size, k.modified_at));
    let analyzer = job.analyzer.as_ref().filter(|_| {
        let analyzed = known.is_some_and(|k| k.analyzed);
        job.options.analyze && (!unchanged || !analyzed || job.options.force_reanalyze)
    });
    if unchanged && analyzer.is_none() {
        return Ok(None);
    }
    let tags = tag_reader::read(path);
    let content = MediaScanner::content_hash(path, file.size)?;
    let analysis = analyzer.and_then(|a| analysis(a, path, &job.cancel));
    Ok(Some(Scanned {
        path: path.to_owned(),
        hash,
        file,
        tags,
        content,
        analysis,
    }))
}

/// Une analyse impossible n'empeche pas d'enregistrer le fichier.
fn analysis(analyzer: &AudioAnalyzer, path: &str, cancel: &CancellationToken) -> Option<AudioAnalysisResult> {
    match analyzer.analyze_file(path, cancel) {
        Ok(result) => Some(result),
        Err(AudioError::Canceled) => None,
        Err(error) => {
            tracing::warn!("Analyse impossible : {path} : {error}");
            None
        }
    }
}

// ------------------------------------------------------------------ ecriture

/// Fiches en attente d'ecriture.
#[derive(Default)]
struct Batch {
    added: Vec<MediaItem>,
    updated: Vec<Tracked<MediaItem>>,
    /// Empreintes ajoutees mais pas encore ecrites.
    content: HashSet<String>,
}

impl Batch {
    /// Ecrit le lot ; en cas d'echec il est perdu tout entier, comme en C# (`ChangeTracker.Clear`).
    async fn flush(&mut self, ctx: &mut RadioDbContext) -> Result<(), DbError> {
        let mut batch = std::mem::take(self);
        let mut save = ctx.save();
        save.add_range(&mut batch.added).update_range(&mut batch.updated);
        save.commit().await.map(|_| ())
    }
}

async fn write(ctx: &mut RadioDbContext, root: &ScanRoot, job: &Job, mut results: mpsc::Receiver<Scanned>) -> Result<(), ScanError> {
    let mut batch = Batch::default();
    while let Some(scanned) = results.recv().await {
        if job.cancel.is_canceled() {
            break;
        }
        let path = scanned.path.clone();
        if let Err(error) = write_one(ctx, root, job, scanned, &mut batch).await {
            increment(&job.counters.errors);
            tracing::error!("Ecriture impossible : {path} : {error}");
            batch = Batch::default();
        }
    }
    if job.cancel.is_canceled() {
        return Err(ScanError::Canceled);
    }
    Ok(batch.flush(ctx).await?)
}

async fn write_one(ctx: &mut RadioDbContext, root: &ScanRoot, job: &Job, scanned: Scanned, batch: &mut Batch) -> Result<(), DbError> {
    // Une copie du meme contenu dans le lot courant : on ecrit d'abord pour que la requete de dedoublonnage la voie.
    if batch.content.contains(&scanned.content) {
        batch.flush(ctx).await?;
    }
    let (hash, content) = (scanned.hash.clone(), scanned.content.clone());
    let found = ctx
        .query::<MediaItem>()
        .filter("`StationId` = ? AND `FilePathHash` = ?", params![root.station_id, &hash])
        .tracked_first()
        .await?;

    // Dedoublonnage par contenu (dans la station)
    let original = ctx
        .query::<MediaItem>()
        .filter(
            "`StationId` = ? AND `ContentHash` = ? AND `FilePathHash` <> ? AND `DuplicateOfId` IS NULL",
            params![root.station_id, &content, &hash],
        )
        .order_by("`Id`")
        .column::<i64>("`Id`")
        .await?;
    if original.is_some() {
        increment(&job.counters.duplicates);
    }
    match found {
        Some(mut item) => {
            apply(&mut item, scanned, job.options.keep_metadata);
            item.duplicate_of_id = original;
            batch.updated.push(item);
            increment(&job.counters.updated);
        }
        None => {
            let mut item = new_item(root, scanned);
            item.duplicate_of_id = original;
            batch.added.push(item);
            increment(&job.counters.added);
        }
    }
    batch.content.insert(content);
    if batch.added.len() + batch.updated.len() >= BATCH {
        batch.flush(ctx).await?;
    }
    Ok(())
}

fn new_item(root: &ScanRoot, scanned: Scanned) -> MediaItem {
    let mut item = MediaItem {
        station_id: root.station_id,
        file_path_hash: scanned.hash.clone(),
        kind: root.default_kind,
        category_id: root.default_category_id,
        ..Default::default()
    };
    apply(&mut item, scanned, false);
    item
}

fn apply(item: &mut MediaItem, s: Scanned, keep_metadata: bool) {
    item.file_path = s.path;
    item.file_size = s.file.size;
    item.file_modified_at = s.file.modified_at;
    item.is_missing = false;
    item.updated_at = DateTime::utc_now();
    item.content_hash = Some(s.content);
    let t = s.tags;
    if !keep_metadata {
        (item.title, item.artist, item.album, item.album_artist) = (t.title, t.artist, t.album, t.album_artist);
        (item.year, item.genre, item.publisher, item.isrc, item.comment) = (t.year, t.genre, t.publisher, t.isrc, t.comment);
    } else {
        // Metadonnees curees conservees ; on complete seulement ce qui manque.
        if text::is_blank(Some(&item.title)) {
            item.title = t.title;
        }
        if text::is_blank(Some(&item.artist)) {
            item.artist = t.artist;
        }
        fill(&mut item.album, t.album);
        fill(&mut item.album_artist, t.album_artist);
        fill(&mut item.year, t.year);
        fill(&mut item.genre, t.genre);
        fill(&mut item.publisher, t.publisher);
        fill(&mut item.isrc, t.isrc);
    }
    item.search_text = normalize_search_text(&[
        Some(&item.artist),
        Some(&item.title),
        item.album.as_deref(),
        item.album_artist.as_deref(),
    ]);
    fill(&mut item.bpm, t.bpm);
    // droits d'auteur : jamais ecrases si saisis a la main
    fill(&mut item.composer, t.composer);
    fill(&mut item.author, t.author);
    fill(&mut item.musical_key, t.musical_key);
    if t.duration_ms > 0 {
        item.duration_ms = t.duration_ms;
    }
    (item.sample_rate, item.channels, item.bitrate_kbps) = (t.sample_rate, t.channels, t.bitrate_kbps);
    // colonne 32 : « MPEG Version 1 Audio, Layer 3 VBR » deborde
    item.codec = t.codec.map(|c| text::truncate(&c, 32).to_owned());
    if let Some(a) = s.analysis {
        MediaScanner::apply_analysis(item, a);
    }
}

fn fill<T>(field: &mut Option<T>, value: Option<T>) {
    if field.is_none() {
        *field = value;
    }
}

// ------------------------------------------------------------------ chemins

/// Chemin absolu, sans « . » ni « .. » (`Path.GetFullPath`) ; les liens ne sont pas suivis.
fn full_path(path: &str) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let mut full = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            part => full.push(part),
        }
    }
    let mut full = full.to_string_lossy().into_owned();
    if path.ends_with(is_separator) && !full.ends_with(MAIN_SEPARATOR) {
        full.push(MAIN_SEPARATOR);
    }
    full
}

fn normalize_dir(directory: &str) -> String {
    let mut directory = full_path(directory);
    if !directory.ends_with(MAIN_SEPARATOR) {
        directory.push(MAIN_SEPARATOR);
    }
    directory
}

fn path_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) { text::eq_ignore_case(a, b) } else { a == b }
}

fn path_starts_with(path: &str, directory: &str) -> bool {
    path.get(..directory.len()).is_some_and(|start| path_eq(start, directory))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scannable_files_have_a_known_extension_and_no_leading_dot() {
        for (path, expected) in [
            ("/m/a.mp3", true),
            ("/m/A - B.FLAC", true),
            ("/m/._a.mp3", false),
            ("/m/.mp3", false),
            ("/m/a.txt", false),
            ("/m.mp3/a", false),
            ("/m/a.", false),
        ] {
            assert_eq!(is_scannable(path, None), expected, "{path}");
        }
        assert!(is_scannable("/m/a.TXT", Some(&[".txt".into()])));
        assert!(!is_scannable("/m/a.mp3", Some(&[".txt".into()])));
    }

    #[cfg(unix)]
    #[test]
    fn paths_are_compared_once_normalized() {
        assert_eq!(full_path("/a//b/./c/../d"), "/a/b/d");
        assert_eq!(normalize_dir("/a/b"), "/a/b/");
        assert_eq!(normalize_dir("/a/b/"), "/a/b/");
        let foreign = ["/srv/audio/autre/".to_owned()];
        assert!(MediaScanner::is_under_any("/srv/audio/autre/x.mp3", &foreign));
        assert!(MediaScanner::is_under_any("/srv/audio/autre", &foreign));
        assert!(!MediaScanner::is_under_any("/srv/audio/autres/x.mp3", &foreign));
        assert!(!MediaScanner::is_under_any("/srv/audio/x.mp3", &[]));
    }
}
