//! Porte de `Encoders/StereoToolStore.cs`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use radio_contracts::text::{is_blank, len, truncate};
use radio_contracts::{DateTime, StereoToolStsDto, json};
use radio_server_encoders::processing::{StereoToolLaunch, StsCheck, sts_validator};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use self::files::{IndexEntry, IndexFile};
use crate::error::{CoreError, Result};
use crate::support::{file_stem, full_text_path, hex, lock, modified_utc, read_text, with_path};

mod files {
    use radio_contracts::{DateTime, record};

    record! {
        pub struct IndexEntry {
            pub file_name: String,
            pub name: String,
            pub uploaded_at_utc: DateTime,
            pub uploaded_by: Option<String>,
            pub size_bytes: i64,
            pub sha256: String,
        }
    }

    record! {
        pub struct IndexFile {
            pub active: Option<String>,
            pub entries: Vec<IndexEntry>,
            pub licence_updated_utc: Option<DateTime>,
        }
    }
}

/// Fichiers du traitement Stereo Tool integre d'une station (ADR-0041), sous `/var/lib/radio-server/stereotool/<STATION>/` (dossier 0700) :
///
/// - `sts/` : les presets deposes (nom horodate, les 10 derniers gardes, l'actif jamais supprime) ; `index.json` : nom d'origine, depot, auteur, taille,
///   SHA-256 de chacun et le preset actif.
/// - `licence.key` (0600) : la licence, ecrite par l'API ou la ligne de commande, lue par le seul serveur pour la passer a stereo_tool_cmd a chaque
///   demarrage. Jamais en base (les sauvegardes de la base circulent), comme la cle privee TLS (ADR-0039).
/// - `home/` : HOME du processus Stereo Tool ; `status.json` : dernier etat ecrit par le serveur, lu par `radio-server stereotool status`.
///
/// Ecritures atomiques (fichier temporaire puis renommage) : la ligne de commande et le serveur peuvent ecrire sans se marcher dessus. Les clones
/// partagent le meme verrou ; appels brefs et bloquants (petits fichiers locaux).
#[derive(Clone)]
pub struct StereoToolStore {
    station_code: String,
    directory: PathBuf,
    gate: Arc<Mutex<()>>,
}

/// Ce qu'on peut dire de la licence sans la montrer : enregistree ou non, ses quatre derniers caracteres, sa date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LicenceInfo {
    pub registered: bool,
    pub suffix: Option<String>,
    pub updated_utc: Option<DateTime>,
}

impl StereoToolStore {
    pub const HISTORY_KEPT: usize = 10;

    pub fn new(root: &Path, station_code: &str) -> Self {
        StereoToolStore {
            station_code: station_code.to_owned(),
            directory: root.join(station_code),
            gate: Arc::default(),
        }
    }

    pub fn station_code(&self) -> &str {
        &self.station_code
    }

    pub fn station_directory(&self) -> &Path {
        &self.directory
    }

    pub fn sts_directory(&self) -> PathBuf {
        self.directory.join("sts")
    }

    pub fn home_directory(&self) -> PathBuf {
        self.directory.join("home")
    }

    pub fn licence_path(&self) -> PathBuf {
        self.directory.join("licence.key")
    }

    pub fn index_path(&self) -> PathBuf {
        self.directory.join("index.json")
    }

    pub fn status_path(&self) -> PathBuf {
        self.directory.join("status.json")
    }

    /// Racine par defaut : RADIO_STEREOTOOL_DIR (image Docker : /var/lib/radio-server/stereotool), sinon a cote du binaire.
    pub fn default_root(configured: Option<&str>, base_directory: &Path) -> PathBuf {
        match configured.filter(|c| !is_blank(Some(c))) {
            Some(configured) => PathBuf::from(configured),
            None => base_directory.join("stereotool"),
        }
    }

    pub fn ensure_directories(&self) -> io::Result<()> {
        create_private(&self.directory)?;
        create_private(&self.sts_directory())?;
        create_private(&self.home_directory())
    }

    fn read_index(&self) -> IndexFile {
        let read = read_text(&self.index_path()).ok();
        if let Some(index) = read.and_then(|text| json::WEB.from_str::<Option<IndexFile>>(&text).ok()) {
            return index.unwrap_or_default();
        }
        // Index absent ou illisible : on repart des fichiers presents.
        let files = fs::read_dir(self.sts_directory()).into_iter().flatten().flatten();
        let mut entries: Vec<IndexEntry> = files
            .filter(|f| f.path().is_file())
            .filter_map(|f| {
                let name = f.file_name().into_string().ok().filter(|n| n.ends_with(".sts"))?;
                Some(IndexEntry {
                    file_name: name.clone(),
                    name,
                    uploaded_at_utc: modified_utc(&f.path()).ok()?,
                    uploaded_by: None,
                    size_bytes: f.metadata().ok()?.len() as i64,
                    sha256: sha256_file(&f.path()),
                })
            })
            .collect();
        entries.sort_by(|a, b| b.file_name.cmp(&a.file_name));
        IndexFile {
            active: entries.first().map(|e| e.file_name.clone()),
            entries,
            licence_updated_utc: None,
        }
    }

    fn write_index(&self, index: &IndexFile) -> io::Result<()> {
        write_atomic(&self.index_path(), &json::FILE.to_vec(index)?, false)
    }

    /// Preset actif (`None` : aucun depose, Stereo Tool tourne avec ses reglages par defaut).
    pub fn active(&self) -> Option<StereoToolStsDto> {
        let _gate = lock(&self.gate);
        let index = self.read_index();
        let entry = index.entries.iter().find(|e| Some(&e.file_name) == index.active.as_ref())?;
        self.sts_directory()
            .join(&entry.file_name)
            .is_file()
            .then(|| to_dto(entry, index.active.as_deref()))
    }

    pub fn active_file_path(&self) -> Option<PathBuf> {
        Some(self.sts_directory().join(self.active()?.file_name))
    }

    /// Presets gardes, le plus recent d'abord.
    pub fn history(&self) -> Vec<StereoToolStsDto> {
        let _gate = lock(&self.gate);
        let index = self.read_index();
        let directory = self.sts_directory();
        let present = index.entries.iter().filter(|e| directory.join(&e.file_name).is_file());
        present.map(|e| to_dto(e, index.active.as_deref())).collect()
    }

    /// Verifie (indulgent, [`sts_validator`]), garde et active un preset. [`CoreError::Argument`] (message francais) pour un fichier refuse ou une taille
    /// recue differente de celle annoncee. Les 10 derniers presets restent, l'actif n'est jamais supprime.
    pub async fn save_sts(
        &self,
        content: impl AsyncRead + Unpin,
        original_name: &str,
        uploaded_by: Option<&str>,
        declared_length: Option<i64>,
    ) -> Result<(StereoToolStsDto, StsCheck)> {
        const MAX: i64 = sts_validator::MAX_BYTES;
        let mut bytes = Vec::new();
        // Un octet de trop suffit pour savoir qu'il est trop gros.
        content.take(MAX as u64 + 1).read_to_end(&mut bytes).await?;
        let length = bytes.len() as i64;
        if let Some(declared) = declared_length.filter(|d| *d != length && length <= MAX) {
            return Err(CoreError::argument(format!(
                "Envoi incomplet : {length} octets reçus sur {declared} annoncés. Recommencez."
            )));
        }
        let name = safe_name(Some(original_name));
        let head = &bytes[..bytes.len().min(sts_validator::HEAD_BYTES)];
        let check = sts_validator::check(head, length, Some(&name));
        if !check.accepted {
            return Err(CoreError::argument(format!(
                "Preset refusé : {}.",
                check.refusal.unwrap_or_default()
            )));
        }
        self.ensure_directories()?;
        let _gate = lock(&self.gate);
        let now = DateTime::utc_now();
        let directory = self.sts_directory();
        let stem = format!("{}-{}", now.naive().format("%Y%m%d-%H%M%S"), slug(file_stem(&name)));
        let file_name = std::iter::once(format!("{stem}.sts"))
            .chain((2..).map(|i| format!("{stem}-{i}.sts")))
            .find(|f| !directory.join(f).exists())
            .unwrap_or_default();
        write_atomic(&directory.join(&file_name), &bytes, false)?;
        let entry = IndexEntry {
            file_name: file_name.clone(),
            name,
            uploaded_at_utc: now,
            uploaded_by: uploaded_by.map(str::to_owned),
            size_bytes: length,
            sha256: hex(&Sha256::digest(&bytes)),
        };
        let kept = to_dto(&entry, Some(&file_name));
        let mut index = self.read_index();
        index.entries.retain(|e| e.file_name != file_name);
        index.entries.insert(0, entry);
        // Garde : les 10 plus recents ; l'actif (le nouveau) est le premier.
        for old in index.entries.split_off(index.entries.len().min(Self::HISTORY_KEPT)) {
            // Un fichier qui reste ne gene personne : l'index ne le cite plus.
            _ = fs::remove_file(directory.join(old.file_name));
        }
        index.active = Some(file_name);
        self.write_index(&index)?;
        Ok((kept, check))
    }

    /// Reactive un preset garde (retour arriere). Erreur si le fichier n'est plus la.
    pub fn activate(&self, file_name: &str) -> Result<StereoToolStsDto> {
        let _gate = lock(&self.gate);
        let mut index = self.read_index();
        let entry = index.entries.iter().find(|e| e.file_name == file_name);
        let entry = entry.ok_or_else(|| CoreError::argument(format!("Preset inconnu : {file_name}.")))?;
        if !self.sts_directory().join(&entry.file_name).is_file() {
            return Err(CoreError::argument(format!(
                "Le fichier du preset {file_name} a disparu du serveur."
            )));
        }
        let kept = to_dto(entry, Some(file_name));
        index.active = Some(file_name.to_owned());
        self.write_index(&index)?;
        Ok(kept)
    }

    // ------------------------------------------------------------------ licence (ecriture seule vue de l'exterieur)

    /// Forme d'une cle Stereo Tool : une ligne, « < » au debut, « > » a la fin (aide de stereo_tool_cmd). Message francais si invalide.
    pub fn licence_error(key: Option<&str>) -> Option<&'static str> {
        let key = key.unwrap_or_default().trim();
        if key.is_empty() {
            Some("Clé vide : collez la clé de licence Stereo Tool reçue de Thimeo.")
        } else if key.contains(['\n', '\r']) {
            Some("La clé tient sur une seule ligne.")
        } else if !key.starts_with('<') || !key.ends_with('>') {
            Some("Une clé Stereo Tool commence par « < » et finit par « > » : copiez-la en entier, chevrons compris.")
        } else if !(8..=4096).contains(&len(key)) {
            Some("Longueur de clé inattendue : vérifiez la copie.")
        } else {
            None
        }
    }

    pub fn set_licence(&self, key: &str) -> Result<()> {
        if let Some(error) = Self::licence_error(Some(key)) {
            return Err(CoreError::argument(error));
        }
        self.ensure_directories()?;
        let _gate = lock(&self.gate);
        write_atomic(&self.licence_path(), key.trim().as_bytes(), true)?;
        self.note_licence_change()?;
        Ok(())
    }

    pub fn clear_licence(&self) -> io::Result<bool> {
        let _gate = lock(&self.gate);
        match fs::remove_file(self.licence_path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            removed => with_path(&self.licence_path(), removed)?,
        }
        self.note_licence_change()?;
        Ok(true)
    }

    fn note_licence_change(&self) -> io::Result<()> {
        let mut index = self.read_index();
        index.licence_updated_utc = Some(DateTime::utc_now());
        self.write_index(&index)
    }

    /// La licence, pour la ligne de commande de stereo_tool_cmd seulement (jamais renvoyee par l'API).
    pub(crate) fn read_licence(&self) -> Option<String> {
        let key = read_text(&self.licence_path()).ok()?.trim().to_owned();
        (!key.is_empty()).then_some(key)
    }

    pub fn licence_info(&self) -> LicenceInfo {
        match self.read_licence() {
            Some(key) => LicenceInfo {
                registered: true,
                suffix: Some(StereoToolLaunch::key_suffix(&key)),
                updated_utc: modified_utc(&self.licence_path()).ok(),
            },
            None => LicenceInfo::default(),
        }
    }

    pub fn licence_text(registered: bool, suffix: Option<&str>) -> String {
        if registered {
            format!("Licence enregistrée (se termine par …{})", suffix.unwrap_or_default())
        } else {
            "Licence non enregistrée (Stereo Tool ajoute son annonce)".to_owned()
        }
    }

    /// Marqueur de changement (index et licence) : le serveur relance Stereo Tool quand il bouge (depot par la ligne de commande).
    pub fn change_stamp(&self) -> String {
        let stamp = |path: &Path| match modified_utc(path) {
            Ok(modified) => modified.ticks().to_string(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => "-".to_owned(),
            Err(_) => "?".to_owned(),
        };
        format!("{}/{}", stamp(&self.index_path()), stamp(&self.licence_path()))
    }

    /// Etat informatif : une ecriture impossible n'est jamais bloquante.
    pub fn write_status(&self, json: &str) {
        _ = self
            .ensure_directories()
            .and_then(|()| write_atomic(&self.status_path(), json.as_bytes(), false));
    }
}

fn to_dto(e: &IndexEntry, active: Option<&str>) -> StereoToolStsDto {
    StereoToolStsDto {
        name: e.name.clone(),
        file_name: e.file_name.clone(),
        uploaded_at_utc: e.uploaded_at_utc,
        uploaded_by: e.uploaded_by.clone(),
        size_bytes: e.size_bytes,
        sha256: e.sha256.clone(),
        is_active: Some(e.file_name.as_str()) == active,
    }
}

/// Seul le dernier dossier est prive ; ses parents gardent les droits habituels.
fn create_private(directory: &Path) -> io::Result<()> {
    if let Some(parent) = directory.parent() {
        with_path(parent, fs::create_dir_all(parent))?;
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(directory) {
        Err(_) if directory.is_dir() => Ok(()),
        created => with_path(directory, created),
    }
}

/// Nom affichable d'origine, sans chemin ni caracteres de controle ; « preset.sts » si vide.
pub fn safe_name(name: Option<&str>) -> String {
    let last = name.unwrap_or_default().rsplit(['\\', '/']).next().unwrap_or_default();
    let clean: String = last.trim().chars().filter(|c| !c.is_control()).collect();
    let clean = truncate(&clean, 120);
    if clean.is_empty() {
        "preset.sts".to_owned()
    } else {
        clean.to_owned()
    }
}

fn slug(text: &str) -> String {
    let mut slug = String::new();
    for c in text.nfd() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if matches!(c, ' ' | '-' | '_' | '.') && !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug = slug[..slug.len().min(60)].trim_matches('-');
    if slug.is_empty() { "preset".to_owned() } else { slug.to_owned() }
}

fn sha256_file(path: &Path) -> String {
    fs::read(path).map(|bytes| hex(&Sha256::digest(bytes))).unwrap_or_default()
}

/// Le fichier temporaire d'une ecriture, efface si elle echoue.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        // Deja renomme : rien a effacer.
        _ = fs::remove_file(&self.0);
    }
}

fn write_atomic(path: &Path, content: &[u8], secret: bool) -> io::Result<()> {
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let temporary = Temporary(PathBuf::from(format!("{}.{suffix}.tmp", full_text_path(path))));
    let mut options = fs::File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, if secret { 0o600 } else { 0o640 });
    let mut file = with_path(&temporary.0, options.open(&temporary.0))?;
    file.write_all(content)?;
    drop(file);
    with_path(path, fs::rename(&temporary.0, path))?;
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
