//! Porte de `MediaUploadService.cs`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use radio_audio::CancellationToken;
use radio_contracts::{DateTime, MediaUploadRequest, MediaUploadResultDto, text};
use radio_server_data::scanning::{DEFAULT_EXTENSIONS, MediaScanner, ScanError, is_scannable};
use radio_server_data::{
    Category, DbError, MediaItem, RadioDb, RadioDbContext, ScanRoot, Station, hash_path, is_refused_write, normalize_search_text, params,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;
use crate::media_library_service::{detail_of, incompatible, secondary_of};
use crate::support::{extension, file_stem, full_text_path, with_path};

/// Longueur maximale d'un nom de fichier range (extension comprise).
pub const MAX_FILE_NAME_LENGTH: usize = 200;
/// Un nom de fichier fait 255 octets au plus sous Linux ; la place du suffixe « (9999) » est reservee.
const MAX_FILE_NAME_BYTES: usize = 255 - " (9999)".len();
const PART_PREFIX: &str = ".upload-";
const FORBIDDEN: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
/// Commentaire d'une fiche : 1 024 caracteres en base.
const MAX_COMMENT: usize = 1024;

/// Ajout d'un fichier depuis un poste vers le stockage du serveur (ADR-0035) : le corps HTTP est ecrit en flux dans la racine de scan de la categorie (sinon de
/// sa famille, sinon la premiere racine active) sous un nom assaini, puis le fichier passe par le chemin « un seul fichier » du scanner (tags, analyse, forme
/// d'onde) comme s'il avait ete pose par la surveillance. Un contenu deja present (meme empreinte) n'est pas garde : la fiche existante est renvoyee avec un
/// avertissement ; un contenu dont la fiche etait « fichier manquant » est relie a sa fiche (historique et marqueurs conserves). Rien n'est ecrit en base tant
/// que le fichier n'est pas complet.
#[derive(Clone)]
pub struct MediaUploadService {
    db: RadioDb,
    scanner: MediaScanner,
}

/// Efface un fichier quand on l'abandonne, sauf si on le garde : un envoi interrompu ne laisse rien dans la mediatheque.
struct Discard(Option<PathBuf>);

impl Discard {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Discard {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            // Deja parti, ou impossible a effacer : rien de mieux a faire ici.
            drop(std::fs::remove_file(path));
        }
    }
}

/// Fichier recu en entier, encore sous son nom provisoire.
struct Received {
    part: PathBuf,
    discard: Discard,
    length: i64,
    root: ScanRoot,
    directory: String,
    safe_name: String,
    category: Category,
    time_zone: String,
}

impl MediaUploadService {
    pub fn new(db: &RadioDb, scanner: MediaScanner) -> Self {
        MediaUploadService { db: db.clone(), scanner }
    }

    /// Recoit le fichier et cree (ou retrouve) la fiche. `added_by` : compte du poste (jeton). [`CoreError::Argument`] = requete refusee (400) : categorie
    /// inconnue, extension non geree, aucune racine de stockage, taille recue differente ; [`CoreError::InvalidOperation`] = etat du serveur (409) : racine
    /// absente du disque.
    ///
    /// Abandonner l'appel pendant la reception efface le fichier provisoire ; une fois le fichier recu, le rangement va au bout.
    pub async fn upload(
        &self,
        station_id: i32,
        request: &MediaUploadRequest,
        body: impl AsyncRead + Send + Unpin,
        added_by: &str,
    ) -> Result<MediaUploadResultDto> {
        let received = self.receive(station_id, request, body).await?;
        let work = {
            let (service, request, added_by) = (self.clone(), request.clone(), added_by.to_owned());
            async move { service.store(station_id, &request, received, &added_by).await }
        };
        match tokio::spawn(work).await {
            Ok(result) => result,
            Err(error) => Err(CoreError::Io(io::Error::other(error))),
        }
    }

    async fn receive(&self, station_id: i32, request: &MediaUploadRequest, mut body: impl AsyncRead + Send + Unpin) -> Result<Received> {
        let mut db = self.db.context();
        let category = db
            .query::<Category>()
            .filter("`Id` = ? AND `StationId` = ?", params![request.category_id, station_id])
            .first()
            .await?
            .ok_or_else(|| CoreError::Argument(format!("Catégorie #{} inconnue pour cette station", request.category_id)))?;
        let roots = db
            .query::<ScanRoot>()
            .filter("`StationId` = ? AND `IsEnabled`", params![station_id])
            .order_by("`Id`")
            .to_list()
            .await?;
        let paths = category_file_paths(&mut db, station_id, &category).await?;
        let (root, directory) = choose_target(&roots, &category, &paths, |d| Path::new(d).is_dir()).ok_or_else(|| {
            CoreError::argument("aucune racine de stockage : déclarez un dossier avec « root add » avant d'ajouter des fichiers")
        })?;
        let root = root.clone();
        let time_zone = db
            .query::<Station>()
            .filter("`Id` = ?", params![station_id])
            .column::<String>("`TimeZone`")
            .await?
            .unwrap_or_default();
        if !Path::new(&directory).is_dir() {
            return Err(CoreError::invalid(format!(
                "racine de stockage introuvable sur le serveur : {directory}"
            )));
        }

        let safe_name = sanitize_file_name(&request.file_name);
        let ext = extension(&safe_name);
        if !is_scannable(&format!("x{ext}"), None) {
            let mut known = DEFAULT_EXTENSIONS.to_vec();
            known.sort_unstable();
            return Err(CoreError::Argument(format!(
                "extension non prise en charge : « {} » (attendu : {})",
                if ext.is_empty() { "(aucune)" } else { ext },
                known.join(", ")
            )));
        }

        // 1. Le corps est ecrit dans un fichier temporaire de la racine (meme volume : le renommage final est atomique).
        let part = Path::new(&directory).join(format!("{PART_PREFIX}{}.part", Uuid::new_v4().simple()));
        let mut file = match tokio::fs::File::create_new(&part).await {
            // Dossier qui n'appartient pas au compte du service : 409 avec la marche a suivre, plutot qu'une erreur 500 muette.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(CoreError::InvalidOperation(format!(
                    "le serveur n'a pas le droit d'écrire dans {directory} : donnez ce dossier au compte du service (chown -R radio:radio)"
                )));
            }
            file => with_path(&part, file)?,
        };
        let discard = Discard(Some(part.clone()));
        let mut buffer = vec![0; 1 << 16];
        let mut length = 0i64;
        loop {
            let read = body.read(&mut buffer).await?;
            if read == 0 {
                break;
            }
            with_path(&part, file.write_all(&buffer[..read]).await)?;
            length += read as i64;
        }
        with_path(&part, file.flush().await)?;
        drop(file);
        if length == 0 {
            return Err(CoreError::argument("fichier vide"));
        }
        if request.length > 0 && length != request.length {
            return Err(CoreError::Argument(format!(
                "taille reçue ({length} octets) différente de la taille annoncée ({} octets) : envoi interrompu ?",
                request.length
            )));
        }
        Ok(Received {
            part,
            discard,
            length,
            root,
            directory,
            safe_name,
            category,
            time_zone,
        })
    }

    async fn store(
        &self,
        station_id: i32,
        request: &MediaUploadRequest,
        received: Received,
        added_by: &str,
    ) -> Result<MediaUploadResultDto> {
        let mut db = self.db.context();
        // 2. Contenu deja connu de la station ?
        let (part, length) = (full_text_path(&received.part), received.length);
        let content_hash = tokio::task::spawn_blocking(move || MediaScanner::content_hash(&part, length))
            .await
            .map_err(io::Error::other)??;
        let existing = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `ContentHash` = ?", params![station_id, content_hash])
            .order_by("`IsMissing`, `Id`")
            .tracked_first()
            .await?;
        if let Some(item) = existing.as_ref().filter(|m| !m.is_missing) {
            tracing::info!(
                "Ajout refuse : contenu deja present (#{} {}) pour {}",
                item.id,
                item.title,
                request.file_name
            );
            let place = if item.is_enabled { "" } else { " (hors diffusion)" };
            let secondary = secondary_of(&mut db, item.id).await?;
            return Ok(MediaUploadResultDto {
                created: false,
                stored_path: item.file_path.clone(),
                warning: Some(format!("fichier identique déjà présent : {}{place}", item.title)),
                item: detail_of(&mut db, item, &secondary).await?,
            });
        }

        // 3. Nom definitif, sans ecraser un fichier existant.
        let stored = move_to_final_name(&received.part, Path::new(&received.directory), &received.safe_name)?;
        received.discard.keep();
        let stored_path = full_text_path(&stored);
        // Le fichier n'a pas encore de fiche : en cas d'echec, on ne laisse pas un orphelin dans la racine.
        let mut orphan = Discard(Some(stored));
        let reattached = existing.is_some();
        let mut warning = None;
        if let Some(mut m) = existing {
            // Fiche « fichier manquant » : on la relie au nouveau fichier plutot que d'en creer une seconde (historique, marqueurs manuels conserves).
            m.file_path = stored_path.clone();
            m.file_path_hash = hash_path(&stored_path);
            m.is_missing = false;
            m.analyzed_at = None; // le scanner reanalyse le fichier recu
            m.updated_at = DateTime::utc_now();
            db.update(&mut m).await?;
            orphan.0 = None;
            warning = Some(format!(
                "fichier retrouvé : relié à la fiche existante « {} » (fichier manquant jusqu'ici)",
                m.title
            ));
        }

        // 4. Chemin « un seul fichier » du scanner : tags, empreinte, analyse, forme d'onde.
        let scan = || {
            let cancel = CancellationToken::new();
            let (scanner, root, path) = (&self.scanner, &received.root, &stored_path);
            async move { scanner.scan_file(root, path, true, reattached, &cancel).await }
        };
        let scanned = match scan().await {
            // La surveillance du dossier a cree la fiche pendant notre analyse : la relecture la retrouve. Effacer le fichier laisserait cette fiche sans lui.
            Err(ScanError::Db(error)) if is_refused_write(&error) => scan().await,
            scanned => scanned,
        };
        let scanned = scanned?.ok_or_else(|| CoreError::invalid("le fichier a disparu pendant l'analyse"))?;

        // 5. Complements de la fiche : categorie demandee, titre / artiste du poste, trace de l'ajout.
        let category = &received.category;
        let found = db
            .query::<MediaItem>()
            .filter("`Id` = ?", params![scanned.id])
            .tracked_first()
            .await?;
        let mut item = found.ok_or_else(|| CoreError::invalid("la fiche a disparu pendant l'analyse"))?;
        item.category_id = Some(category.id);
        item.kind = category.kind;
        // Categorie secondaire devenue principale : jamais les deux ; nature changee : plus de categorie secondaire d'une autre nature.
        let secondary = secondary_of(&mut db, item.id).await?;
        let refused = incompatible(&mut db, item.kind, &secondary).await?;
        let (gone, kept): (Vec<_>, Vec<_>) = secondary
            .into_iter()
            .partition(|s| s.category_id == category.id || refused.contains(&s.category_id));
        if !request.keep_file_tags || text::is_blank(Some(&item.title)) {
            if let Some(title) = request.title.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                item.title = title.to_owned();
            }
            if let Some(artist) = &request.artist {
                item.artist = artist.trim().to_owned();
            }
        }
        if text::is_blank(Some(&item.title)) {
            item.title = file_stem(&stored_path).to_owned();
        }
        item.search_text = normalize_search_text(&[
            Some(&item.artist),
            Some(&item.title),
            item.album.as_deref(),
            item.album_artist.as_deref(),
        ]);
        let now = DateTime::utc_now().in_zone(find_time_zone(Some(&received.time_zone)));
        let note = format!("Ajouté depuis le poste par {added_by} le {}", now.naive().format("%d/%m/%Y %H:%M"));
        item.comment = Some(append_note(item.comment.as_deref(), &note));
        item.updated_at = DateTime::utc_now();
        let mut save = db.save();
        save.update(&mut item).remove_range(&gone);
        save.commit().await?;
        orphan.keep();
        if item.analyzed_at.is_none() {
            warning = warning.or_else(|| {
                Some("analyse impossible sur le serveur (ffmpeg absent ou fichier illisible) : durée et marqueurs à vérifier".to_owned())
            });
        }
        tracing::info!(
            "Ajout depuis le poste par {added_by} : {stored_path} -> #{} {} - {} ({})",
            item.id,
            item.artist,
            item.title,
            if reattached { "relie" } else { "cree" }
        );
        Ok(MediaUploadResultDto {
            item: detail_of(&mut db, &item, &kept).await?,
            created: !reattached,
            stored_path,
            warning,
        })
    }
}

impl From<ScanError> for CoreError {
    fn from(error: ScanError) -> Self {
        match error {
            ScanError::Db(error) => CoreError::Db(error),
            ScanError::Io(error) => CoreError::Io(error),
            ScanError::Canceled => CoreError::Io(io::Error::new(io::ErrorKind::Interrupted, "Scan annule")),
        }
    }
}

/// Dossier de destination d'un ajout : celui ou la categorie a deja le plus de fichiers (rangement de la base d'origine, ex. dossiers migres de mAirList),
/// s'il existe et se trouve sous une racine active qui le couvre ; sinon la racine de [`choose_root`]. Avant cela, un titre de rotation partait dans la
/// premiere racine de type Musique, un dossier d'installation vide et sans droits. `None` = aucune racine.
pub fn choose_target<'r>(
    enabled_roots: &'r [ScanRoot],
    category: &Category,
    category_file_paths: &[String],
    directory_exists: impl Fn(&str) -> bool,
) -> Option<(&'r ScanRoot, String)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for directory in category_file_paths.iter().map(|p| directory_of(p)).filter(|d| !d.is_empty()) {
        *counts.entry(directory).or_default() += 1;
    }
    let mut directories: Vec<(&str, usize)> = counts.into_iter().collect();
    directories.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| text::cmp_ordinal(a.0, b.0)));
    for (directory, _) in directories {
        let covering = enabled_roots.iter().filter(|r| covers(r, directory));
        // La racine la plus longue ; a egalite, la premiere.
        let root = covering.reduce(|best, r| if text::len(&r.path) > text::len(&best.path) { r } else { best });
        if let Some(root) = root.filter(|_| directory_exists(directory)) {
            return Some((root, directory.to_owned()));
        }
    }
    choose_root(enabled_roots, category).map(|root| (root, root.path.clone()))
}

/// Racine de destination : celle dont la categorie par defaut est la categorie demandee, sinon celle de la meme famille, sinon la premiere active.
pub fn choose_root<'r>(enabled_roots: &'r [ScanRoot], category: &Category) -> Option<&'r ScanRoot> {
    enabled_roots
        .iter()
        .find(|r| r.default_category_id == Some(category.id))
        .or_else(|| enabled_roots.iter().find(|r| r.default_kind == category.kind))
        .or(enabled_roots.first())
}

/// Chemins des fichiers presents de la categorie, sinon de la plus proche categorie parente qui en a (2 000 au plus).
async fn category_file_paths(db: &mut RadioDbContext, station_id: i32, category: &Category) -> std::result::Result<Vec<String>, DbError> {
    let mut id = Some(category.id);
    for _ in 0..16 {
        let Some(category_id) = id else { break };
        let paths = db
            .query::<MediaItem>()
            .filter(
                "`StationId` = ? AND `CategoryId` = ? AND NOT `IsMissing`",
                params![station_id, category_id],
            )
            .order_by("`Id` DESC")
            .take(2000)
            .columns::<String>("`FilePath`")
            .await?;
        if !paths.is_empty() {
            return Ok(paths);
        }
        id = db
            .query::<Category>()
            .filter("`Id` = ? AND `StationId` = ?", params![category_id, station_id])
            .column::<Option<i32>>("`ParentId`")
            .await?
            .flatten();
    }
    Ok(Vec::new())
}

/// Dossier d'un chemin du serveur, separateurs conserves.
fn directory_of(path: &str) -> &str {
    path.rfind(['/', '\\']).map_or("", |i| &path[..i])
}

/// La racine couvre-t-elle ce dossier : la racine elle-meme, ou un sous-dossier si elle est recursive.
fn covers(root: &ScanRoot, directory: &str) -> bool {
    match directory.strip_prefix(root.path.trim_end_matches(['/', '\\'])) {
        Some("") => true,
        Some(rest) => root.recursive && rest.starts_with(['/', '\\']),
        None => false,
    }
}

/// Nom de fichier sur : dernier segment seulement, caracteres interdits (Windows et Linux) et de controle retires, espaces et points de bord enleves, extension
/// conservee, au plus [`MAX_FILE_NAME_LENGTH`] caracteres et la longueur que le disque accepte. Un nom vide devient « fichier ».
pub fn sanitize_file_name(file_name: &str) -> String {
    let name = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept: String = name
        .chars()
        .filter(|&c| c >= ' ' && c != '\u{7f}' && !FORBIDDEN.contains(&c))
        .collect();
    let name = kept.trim().trim_matches('.').trim();
    let ext = extension(name);
    let stem = name[..name.len() - ext.len()].trim().trim_matches('.').trim();
    let mut stem = if stem.is_empty() { "fichier" } else { stem };
    let max = MAX_FILE_NAME_LENGTH.saturating_sub(text::len(ext)).max(1);
    if text::len(stem) > max {
        stem = text::truncate(stem, max).trim_end();
    }
    let max_bytes = MAX_FILE_NAME_BYTES.saturating_sub(ext.len()).max(4);
    if stem.len() > max_bytes {
        stem = stem[..stem.floor_char_boundary(max_bytes)].trim_end();
    }
    format!("{stem}{ext}")
}

fn move_to_final_name(part: &Path, directory: &Path, safe_name: &str) -> Result<PathBuf> {
    let ext = extension(safe_name);
    let stem = &safe_name[..safe_name.len() - ext.len()];
    for n in 1..10_000 {
        let candidate = directory.join(if n == 1 {
            safe_name.to_owned()
        } else {
            format!("{stem} ({n}){ext}")
        });
        if candidate.is_file() {
            continue;
        }
        match move_new(part, &candidate) {
            Ok(()) => return Ok(candidate),
            // Pose entre le test et le renommage : suffixe suivant.
            Err(_) if candidate.is_file() => {}
            Err(error) => return with_path(&candidate, Err(error)).map_err(CoreError::from),
        }
    }
    Err(CoreError::InvalidOperation(format!(
        "impossible de trouver un nom libre pour « {safe_name} » dans {}",
        directory.display()
    )))
}

/// Renomme sans jamais ecraser : un second lien puis l'effacement du premier nom ; un partage sans liens est renomme directement.
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(error),
        Err(_) if to.exists() => Err(io::ErrorKind::AlreadyExists.into()),
        Err(_) => std::fs::rename(from, to),
    }
}

/// Ajoute une ligne au commentaire (colonne de 1 024 caracteres : l'ancien texte est tronque au besoin, la note reste entiere).
fn append_note(comment: Option<&str>, note: &str) -> String {
    let Some(comment) = comment.filter(|c| !c.trim().is_empty()) else {
        return text::truncate(note, MAX_COMMENT).to_owned();
    };
    let joined = format!("{}\n{note}", comment.trim_end());
    if text::len(&joined) <= MAX_COMMENT {
        return joined;
    }
    match MAX_COMMENT.checked_sub(text::len(note) + 1) {
        None | Some(0) => text::truncate(note, MAX_COMMENT).to_owned(),
        Some(keep) => format!("{}\n{note}", text::truncate(comment, keep).trim_end()),
    }
}

#[cfg(test)]
mod tests {
    use super::{append_note, text};

    #[test]
    fn comment_note_is_appended_without_overflowing_the_column() {
        assert_eq!(append_note(None, "note"), "note");
        assert_eq!(append_note(Some("ancien "), "note"), "ancien\nnote");
        let old = "x".repeat(1020);
        let note = append_note(Some(&old), "Ajouté depuis le poste par julie le 22/09/2026 14:05");
        assert!(text::len(&note) <= 1024);
        assert!(note.ends_with("14:05"));
        assert_eq!(text::len(&append_note(Some(&"é".repeat(1024)), "note")), 1024);
    }
}
