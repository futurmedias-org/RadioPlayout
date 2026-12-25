//! Porte de `Administration/MediaAdminService.cs`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{DateTime, ItemKind, VirtualFolderDto, VirtualFolderMoveResultDto, text, virtual_folder_move_rules};
use radio_server_data::{
    Category, Clock, DbError, MediaItem, MusicTemplate, RadioDb, RadioDbContext, ScanRoot, ScanRun, Station, Tracked, VirtualFolder,
    is_refused_write, list, params, transaction,
};
use regex::Regex;

use crate::error::{CoreError, Result};
use crate::support::{count32, distinct, file_message, full_path, full_text_path, like};

/// Une categorie de la mediatheque d'une station, avec le nombre d'elements presents qui la portent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryInfo {
    pub id: i32,
    pub code: String,
    pub name: String,
    pub kind: ItemKind,
    pub color: Option<String>,
    pub parent_id: Option<i32>,
    pub item_count: i32,
}

/// Une racine de scan d'une station : dossier, recursivite, nature et categorie par defaut des nouveaux fichiers, dernier scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRootInfo {
    pub id: i32,
    pub path: String,
    pub recursive: bool,
    pub is_enabled: bool,
    pub default_kind: ItemKind,
    pub default_category_id: Option<i32>,
    pub default_category_code: Option<String>,
    pub last_scan_at_utc: Option<DateTime>,
}

/// Un passage du scanner (table ScanRuns) : racine, debut, fin, compteurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRunInfo {
    pub id: i64,
    pub scan_root_id: Option<i32>,
    pub started_at_utc: DateTime,
    pub finished_at_utc: Option<DateTime>,
    pub files_seen: i32,
    pub added: i32,
    pub updated: i32,
    pub missing: i32,
    pub duplicates: i32,
    pub errors: i32,
    pub notes: Option<String>,
}

static COLOR_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new("^#[0-9A-Fa-f]{6}$").expect("motif"));

/// Categories et racines de scan d'une station, partage par la ligne de commande (`category add`, `root add`, `scan`) et l'administration web (ADR-0044).
/// L'administration web borne les racines a la mediatheque montee (`RADIO_MEDIA_ROOT`) et exige un dossier existant ; la ligne de commande, lancee par
/// l'exploitant sur la machine, garde sa liberte d'origine. Erreurs : [`CoreError::Argument`] (saisie invalide), [`CoreError::InvalidOperation`] (doublon,
/// element inconnu).
#[derive(Clone)]
pub struct MediaAdminService {
    db: RadioDb,
}

/// Ce qui empeche de supprimer une categorie, par categorie, dans l'ordre ou la suppression le verifie.
type Blockers = HashMap<i32, Vec<String>>;

impl MediaAdminService {
    pub const MAX_CATEGORY_CODE_LENGTH: usize = 32;
    pub const MAX_CATEGORY_NAME_LENGTH: usize = 128;
    pub const MAX_FOLDER_NAME_LENGTH: usize = 128;

    /// Refus ecrit d'une ecriture de dossier que la base a rejetee (index unique (station, chemin) selon la collation de la base, qui peut confondre
    /// « Ete » et « Été » ; parent supprime entre-temps) : un 409 avec sa phrase et son audit, pas un 500 sans corps.
    pub const FOLDER_WRITE_REFUSED: &str = "La base a refusé ce dossier : un dossier de même nom (accents ou casse près) existe déjà à cet endroit, ou le dossier parent vient d'être supprimé. Relisez l'arbre.";

    pub fn new(db: &RadioDb) -> Self {
        MediaAdminService { db: db.clone() }
    }

    // ------------------------------------------------------------------ categories

    pub async fn categories(&self, station_id: i32) -> std::result::Result<Vec<CategoryInfo>, DbError> {
        let mut db = self.db.context();
        let categories = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`SortOrder`, `Code`")
            .to_list()
            .await?;
        let counts = db
            .rows::<(i32, i64)>(
                "SELECT `CategoryId`, COUNT(*) FROM `MediaItems` WHERE `StationId` = ? AND NOT `IsMissing` AND `CategoryId` IS NOT NULL GROUP BY `CategoryId`",
                &params![station_id],
            )
            .await?;
        let counts: HashMap<i32, i64> = counts.into_iter().collect();
        let info = |c: Category| {
            let count = counts.get(&c.id).copied().unwrap_or(0);
            category_info(c, count)
        };
        Ok(categories.into_iter().map(info).collect())
    }

    pub async fn create_category(
        &self,
        station_id: i32,
        code: &str,
        name: Option<&str>,
        kind: ItemKind,
        color: Option<&str>,
    ) -> Result<CategoryInfo> {
        let code = code.trim();
        if code.is_empty() {
            return Err(CoreError::argument("Code de catégorie obligatoire."));
        }
        if text::len(code) > Self::MAX_CATEGORY_CODE_LENGTH {
            return Err(CoreError::argument(format!(
                "Code de catégorie : {} caractères au plus.",
                Self::MAX_CATEGORY_CODE_LENGTH
            )));
        }
        let name = clean_category_name(name, code)?;
        let color = clean_color(color)?;
        check_kind(kind)?;
        let mut db = self.db.context();
        let codes = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .columns::<String>("`Code`")
            .await?;
        if codes.iter().any(|c| eq_ignore_case(c, code)) {
            return Err(CoreError::invalid(format!("La catégorie {code} existe déjà pour cette station.")));
        }
        let mut row = Category {
            station_id,
            code: code.to_owned(),
            name,
            kind,
            color,
            ..Default::default()
        };
        db.add(&mut row).await?;
        Ok(category_info(row, 0))
    }

    /// Nom, nature et couleur d'une categorie ; le code ne change pas (il est repris par les regles, les bouche-trous, la migration).
    pub async fn update_category(
        &self,
        station_id: i32,
        id: i32,
        name: Option<&str>,
        kind: ItemKind,
        color: Option<&str>,
    ) -> Result<CategoryInfo> {
        check_kind(kind)?;
        let mut db = self.db.context();
        let found = db
            .query::<Category>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .tracked_first()
            .await?;
        let mut row = found.ok_or_else(|| CoreError::invalid("Catégorie introuvable : actualisez la page."))?;
        row.name = clean_category_name(name, &row.code)?;
        row.kind = kind;
        row.color = clean_color(color)?;
        db.update(&mut row).await?;
        let present = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND NOT `IsMissing` AND `CategoryId` = ?", params![station_id, id]);
        let count = present.count().await?;
        Ok(category_info(row.into_inner(), count))
    }

    /// Supprime une categorie qui ne sert plus : refusee ([`CoreError::InvalidOperation`], avec ce qu'il faut faire d'abord) si elle porte encore des
    /// elements, des sous-categories, si un creneau d'horloge ou de sequence y tire, ou si une racine de scan la donne par defaut. Ses surcharges de regles
    /// partent avec elle. Faux si elle est inconnue.
    pub async fn delete_category(&self, station_id: i32, id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<Category>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(false) };
        let mut blockers = delete_blockers(&mut db, station_id, std::slice::from_ref(&row)).await?;
        if let Some(reasons) = blockers.remove(&row.id) {
            return Err(CoreError::InvalidOperation(reasons.into_iter().next().unwrap_or_default()));
        }
        db.remove(&row).await?;
        Ok(true)
    }

    /// Pour chaque categorie de la station qui ne peut pas etre supprimee aujourd'hui, ce qui l'en empeche, dans l'ordre ou
    /// [`delete_category`](Self::delete_category) le verifie (memes phrases) ; une categorie absente du dictionnaire peut partir. L'administration web s'en
    /// sert pour griser le bouton « Supprimer » et dire pourquoi. Les elements comptes ici incluent ceux dont le fichier manque
    /// ([`CategoryInfo::item_count`] ne compte que les presents). Huit requetes, quel que soit le nombre de categories.
    pub async fn category_delete_blockers(&self, station_id: i32) -> std::result::Result<Blockers, DbError> {
        let mut db = self.db.context();
        let categories = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .to_list()
            .await?;
        delete_blockers(&mut db, station_id, &categories).await
    }

    // ------------------------------------------------------------------ dossiers virtuels (contrat 1.19)

    /// Cree un dossier virtuel : a la racine, ou sous un dossier de la station. Le nom ne porte pas de « / » (le chemin materialise les niveaux).
    pub async fn create_folder(&self, station_id: i32, name: Option<&str>, parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        let clean = name.unwrap_or_default().trim();
        if clean.is_empty() {
            return Err(CoreError::argument("Nom du dossier obligatoire."));
        }
        if text::len(clean) > Self::MAX_FOLDER_NAME_LENGTH {
            return Err(CoreError::argument(format!(
                "Nom du dossier : {} caractères au plus.",
                Self::MAX_FOLDER_NAME_LENGTH
            )));
        }
        if clean.contains('/') {
            return Err(CoreError::argument("Le nom d'un dossier ne contient pas de « / »."));
        }
        let mut db = self.db.context();
        let created = transaction!(db, {
            lock_folders(&mut db, station_id).await?;
            let mut parent_path = String::new();
            if let Some(p) = parent_id {
                let parent = db
                    .query::<VirtualFolder>()
                    .filter("`Id` = ? AND `StationId` = ?", params![p, station_id])
                    .first()
                    .await?;
                let parent = parent.ok_or_else(|| unknown_folder(p))?;
                parent_path = parent.path.trim_end_matches('/').to_owned();
            }
            let path = format!("{parent_path}/{clean}");
            let paths = db
                .query::<VirtualFolder>()
                .filter("`StationId` = ?", params![station_id])
                .columns::<String>("`Path`")
                .await?;
            if paths.iter().any(|x| eq_ignore_case(x, &path)) {
                return Err(CoreError::invalid(format!("Le dossier « {clean} » existe déjà.")));
            }
            let mut row = VirtualFolder {
                station_id,
                parent_id,
                name: clean.to_owned(),
                path,
                ..Default::default()
            };
            db.add(&mut row).await?;
            Ok::<_, CoreError>(folder_dto(&row))
        });
        created.map_err(folder_write_refused)
    }

    /// Deplace un dossier virtuel sous `parent_id` (`None` : a la racine), avec ses sous-dossiers et ses elements (contrat 1.36). Tout se fait dans une
    /// transaction qui tient le verrou des dossiers de la station : lecture, controles, ecriture. Le sous-arbre se parcourt par `parent_id`, et les chemins
    /// de tout le sous-arbre sont recalcules depuis lui (un chemin perime est repare). Refus : parent inconnu ou d'une autre station
    /// ([`CoreError::Argument`]) ; dans lui-meme ou un de ses sous-dossiers, nom deja pris dans le dossier d'arrivee, ecriture refusee par la base
    /// ([`CoreError::InvalidOperation`]). `None` si le dossier est inconnu. Deja a cette place : rendu tel quel. Sans `confirmed`, rend la question a poser
    /// quand le deplacement change ce que tire une horloge ou une sequence (`applied` faux).
    pub async fn move_folder(
        &self,
        station_id: i32,
        id: i32,
        parent_id: Option<i32>,
        confirmed: bool,
    ) -> Result<Option<VirtualFolderMoveResultDto>> {
        let mut db = self.db.context();
        let moved = transaction!(db, {
            lock_folders(&mut db, station_id).await?;
            let mut folders = db
                .query::<VirtualFolder>()
                .filter("`StationId` = ?", params![station_id])
                .order_by("`Id`")
                .tracked_list()
                .await?;
            let Some(plan) = plan_move(&folders, id, parent_id)? else {
                return Ok(None);
            };
            if plan.already_there {
                return Ok(Some(applied(&folders, id)));
            }
            if !confirmed && let Some((question, detail)) = folder_move_question(&mut db, station_id, &folders, &plan).await? {
                return Ok(Some(VirtualFolderMoveResultDto {
                    applied: false,
                    folder: None,
                    confirm_question: Some(question),
                    confirm_detail: Some(detail),
                }));
            }
            for f in &mut folders {
                if let Some(path) = plan.paths.get(&f.id) {
                    if text::len(path) > 512 {
                        return Err(CoreError::argument(format!("Chemin trop long après le déplacement : « {path} ».")));
                    }
                    f.path.clone_from(path);
                }
                if f.id == id {
                    f.parent_id = parent_id;
                }
            }
            let mut save = db.save();
            save.update_range(&mut folders);
            save.commit().await?;
            Ok::<_, CoreError>(Some(applied(&folders, id)))
        });
        moved.map_err(folder_write_refused)
    }

    /// Supprime un dossier virtuel : ses elements restent en mediatheque, seule l'appartenance part. Refuse ([`CoreError::InvalidOperation`], avec ce qu'il
    /// faut faire d'abord) s'il a des sous-dossiers ou si un creneau d'horloge ou de sequence y tire. Faux s'il est inconnu.
    pub async fn delete_folder(&self, station_id: i32, id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let row = db
            .query::<VirtualFolder>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        let Some(row) = row else { return Ok(false) };
        let children = db
            .query::<VirtualFolder>()
            .filter("`StationId` = ? AND `ParentId` = ?", params![station_id, id]);
        if children.any().await? {
            return Err(CoreError::invalid(format!(
                "Le dossier « {} » a des sous-dossiers : supprimez-les d'abord.",
                row.name
            )));
        }
        // Creneaux qui y tirent, et cas des creneaux Condition qui y tirent (contrat 1.30).
        let clocks = db
            .query::<Clock>()
            .filter(
                "`StationId` = ? AND EXISTS (SELECT 1 FROM `ClockSlots` AS `s` WHERE `s`.`ClockId` = `Clocks`.`Id` AND (`s`.`Source_VirtualFolderId` = ? \
                 OR EXISTS (SELECT 1 FROM `ClockSlotBranches` AS `b` WHERE `b`.`ClockSlotId` = `s`.`Id` AND `b`.`Source_VirtualFolderId` = ?)))",
                params![station_id, id, id],
            )
            .order_by("`Id`")
            .columns::<String>("`Code`")
            .await?;
        if !clocks.is_empty() {
            return Err(CoreError::invalid(format!(
                "Le dossier « {} » sert dans les horloges {} : changez ces créneaux d'abord.",
                row.name,
                clocks.join(", ")
            )));
        }
        let sequences = db
            .query::<MusicTemplate>()
            .filter(
                "`StationId` = ? AND EXISTS (SELECT 1 FROM `MusicTemplateSlots` AS `s` WHERE `s`.`MusicTemplateId` = `MusicTemplates`.`Id` AND `s`.`Source_VirtualFolderId` = ?)",
                params![station_id, id],
            )
            .order_by("`Id`")
            .columns::<String>("`Code`")
            .await?;
        if !sequences.is_empty() {
            return Err(CoreError::invalid(format!(
                "Le dossier « {} » sert dans les séquences {} : changez ces créneaux d'abord.",
                row.name,
                sequences.join(", ")
            )));
        }
        db.remove(&row).await?;
        Ok(true)
    }

    // ------------------------------------------------------------------ racines de scan

    pub async fn roots(&self, station_id: i32) -> std::result::Result<Vec<ScanRootInfo>, DbError> {
        let mut db = self.db.context();
        let roots = db
            .query::<ScanRoot>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Path`")
            .to_list()
            .await?;
        let codes = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .columns::<(i32, String)>("`Id`, `Code`")
            .await?;
        let codes: HashMap<i32, String> = codes.into_iter().collect();
        let info = |r: ScanRoot| {
            let code = r.default_category_id.and_then(|id| codes.get(&id).cloned());
            root_info(r, code)
        };
        Ok(roots.into_iter().map(info).collect())
    }

    /// Racines actives d'une station, telles que le scanner les attend (scan complet).
    pub async fn enabled_roots(&self, station_id: i32) -> std::result::Result<Vec<ScanRoot>, DbError> {
        self.db
            .context()
            .query::<ScanRoot>()
            .filter("`StationId` = ? AND `IsEnabled` = ?", params![station_id, true])
            .order_by("`Id`")
            .to_list()
            .await
    }

    /// Ajoute une racine. `media_root` present (administration web) : le dossier doit etre sous ce point de montage (un chemin relatif s'y rattache) et
    /// exister ; absent (ligne de commande) : chemin rendu absolu, sans autre condition. `category_code` : categorie par defaut des nouveaux fichiers
    /// (code, casse ignoree), facultative.
    pub async fn add_root(
        &self,
        station_id: i32,
        path: &str,
        recursive: bool,
        kind: ItemKind,
        category_code: Option<&str>,
        media_root: Option<&Path>,
    ) -> Result<ScanRootInfo> {
        check_kind(kind)?;
        let full = Self::resolve_root_path(path, media_root)?;
        if media_root.is_some() && !Path::new(&full).is_dir() {
            return Err(CoreError::argument(format!("Dossier introuvable sur le serveur : {full}")));
        }
        let mut db = self.db.context();
        let mut category = None;
        if let Some(typed) = category_code.filter(|c| !c.trim().is_empty()) {
            let categories = db
                .query::<Category>()
                .filter("`StationId` = ?", params![station_id])
                .to_list()
                .await?;
            let exact = categories.iter().find(|c| c.code == typed.trim());
            let found = exact.or_else(|| categories.iter().find(|c| eq_ignore_case(&c.code, typed.trim())));
            let found = found.ok_or_else(|| CoreError::argument(format!("Catégorie inconnue : {typed}")))?;
            category = Some((found.id, found.code.clone()));
        }
        let paths = db
            .query::<ScanRoot>()
            .filter("`StationId` = ?", params![station_id])
            .columns::<String>("`Path`")
            .await?;
        if paths.iter().any(|p| same_text_path(trim_end_separator(p), &full)) {
            return Err(CoreError::invalid(format!(
                "La racine {full} est déjà déclarée pour cette station."
            )));
        }
        if let Some(isolation) = isolation_error(&mut db, station_id, &full).await? {
            return Err(CoreError::InvalidOperation(isolation));
        }
        let (default_category_id, code) = category.unzip();
        let mut root = ScanRoot {
            station_id,
            path: full,
            recursive,
            default_kind: kind,
            default_category_id,
            ..Default::default()
        };
        db.add(&mut root).await?;
        Ok(root_info(root, code))
    }

    /// Dossier de mediatheque propre a une station (ADR-0049) : `<mediatheque>/<CODE>`, sous la mediatheque montee (`RADIO_MEDIA_ROOT`, ex. /srv/audio/AUTRE).
    pub fn station_media_directory(media_root: &Path, station_code: &str) -> PathBuf {
        full_path(media_root).join(station_code)
    }

    /// Racine par defaut d'une station hebergee (ADR-0049) : une station qui n'a encore aucune racine recoit
    /// [`station_media_directory`](Self::station_media_directory) (dossier cree s'il manque, musique, recursive). Une station qui a deja une racine (station
    /// deja installee, /srv/audio) n'est jamais touchee : ses chemins ne bougent pas. Rend la racine creee, ou la raison quand rien n'est fait (deja des
    /// racines, dossier occupe par une autre station, dossier impossible a creer).
    pub async fn ensure_station_root(
        &self,
        station_id: i32,
        station_code: &str,
        media_root: &Path,
    ) -> Result<std::result::Result<ScanRootInfo, String>> {
        let mut db = self.db.context();
        let roots = db.query::<ScanRoot>().filter("`StationId` = ?", params![station_id]);
        if roots.any().await? {
            return Ok(Err("la station a déjà ses racines de scan".to_owned()));
        }
        let directory = Self::station_media_directory(media_root, station_code);
        let text = full_text_path(&directory);
        if let Some(isolation) = isolation_error(&mut db, station_id, &text).await? {
            return Ok(Err(isolation));
        }
        if let Err(error) = std::fs::create_dir_all(&directory) {
            return Ok(Err(format!(
                "dossier {text} impossible à créer : {}",
                file_message(&directory, &error)
            )));
        }
        let root = self
            .add_root(station_id, &text, true, ItemKind::Music, None, Some(media_root))
            .await?;
        Ok(Ok(root))
    }

    /// Active ou desactive une racine (une racine desactivee n'est plus parcourue par un scan complet ni proposee a l'ajout depuis un poste).
    pub async fn set_root_enabled(&self, station_id: i32, id: i32, enabled: bool) -> std::result::Result<bool, DbError> {
        let mut db = self.db.context();
        let root = db
            .query::<ScanRoot>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .tracked_first()
            .await?;
        let Some(mut root) = root else { return Ok(false) };
        root.is_enabled = enabled;
        db.update(&mut root).await?;
        Ok(true)
    }

    /// Retire une racine de la liste (les elements deja scannes restent en mediatheque) ; `None` si inconnue.
    pub async fn remove_root(&self, station_id: i32, id: i32) -> std::result::Result<Option<ScanRootInfo>, DbError> {
        let mut db = self.db.context();
        let root = db
            .query::<ScanRoot>()
            .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
            .first()
            .await?;
        let Some(root) = root else { return Ok(None) };
        db.remove(&root).await?;
        Ok(Some(root_info(root, None)))
    }

    /// Les derniers passages du scanner (10 d'ordinaire), le plus recent d'abord.
    pub async fn recent_scans(&self, station_id: i32, take: i32) -> std::result::Result<Vec<ScanRunInfo>, DbError> {
        let runs = self
            .db
            .context()
            .query::<ScanRun>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`Id` DESC")
            .take(i64::from(take.clamp(1, 100)))
            .to_list()
            .await?;
        let info = |r: ScanRun| ScanRunInfo {
            id: r.id,
            scan_root_id: r.scan_root_id,
            started_at_utc: r.started_at,
            finished_at_utc: r.finished_at,
            files_seen: r.files_seen,
            added: r.added,
            updated: r.updated,
            missing: r.missing,
            duplicates: r.duplicates,
            errors: r.errors,
            notes: r.notes,
        };
        Ok(runs.into_iter().map(info).collect())
    }

    /// Chemin absolu d'une racine, sans barre finale. Avec `media_root` : un chemin relatif s'y rattache et le resultat doit rester dessous (« .. » qui en
    /// sort refuse).
    pub fn resolve_root_path(path: &str, media_root: Option<&Path>) -> Result<String> {
        let raw = path.trim();
        if raw.is_empty() {
            return Err(CoreError::argument("Chemin de la racine obligatoire."));
        }
        let Some(media_root) = media_root else {
            return Ok(full_text_path(&full_path(Path::new(raw))));
        };
        let root = full_path(media_root);
        let full = full_path(&root.join(raw));
        let (root, full) = (full_text_path(&root), full_text_path(&full));
        if !same_text_path(&full, &root) && !starts_with(&full, &with_separator(&root)) {
            return Err(CoreError::argument(format!(
                "La racine doit se trouver sous la médiathèque montée ({root}) : {full} est en dehors."
            )));
        }
        Ok(full)
    }
}

// ------------------------------------------------------------------ categories

fn category_info(c: Category, count: i64) -> CategoryInfo {
    CategoryInfo {
        id: c.id,
        code: c.code,
        name: c.name,
        kind: c.kind,
        color: c.color,
        parent_id: c.parent_id,
        item_count: count32(count),
    }
}

fn check_kind(kind: ItemKind) -> Result<()> {
    if kind.name().is_none() {
        return Err(CoreError::argument("Nature inconnue."));
    }
    Ok(())
}

fn clean_category_name(name: Option<&str>, code: &str) -> Result<String> {
    let name = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or(code);
    if text::len(name) > MediaAdminService::MAX_CATEGORY_NAME_LENGTH {
        return Err(CoreError::argument(format!(
            "Nom de catégorie : {} caractères au plus.",
            MediaAdminService::MAX_CATEGORY_NAME_LENGTH
        )));
    }
    Ok(name.to_owned())
}

fn clean_color(color: Option<&str>) -> Result<Option<String>> {
    let Some(color) = color.map(str::trim).filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    if !COLOR_PATTERN.is_match(color) {
        return Err(CoreError::argument("Couleur : format #RRGGBB attendu (ex. #6C9CFF)."));
    }
    Ok(Some(color.to_ascii_uppercase()))
}

async fn delete_blockers(db: &mut RadioDbContext, station_id: i32, categories: &[Category]) -> std::result::Result<Blockers, DbError> {
    let station = params![station_id];
    let items: HashMap<i32, i64> = db
        .rows::<(i32, i64)>(
            "SELECT `CategoryId`, COUNT(*) FROM `MediaItems` WHERE `StationId` = ? AND `CategoryId` IS NOT NULL GROUP BY `CategoryId`",
            &station,
        )
        .await?
        .into_iter()
        .collect();
    // Categories secondaires : une categorie qui en porte ne part pas, ses titres seraient retires de sa rotation sans le dire.
    let secondary: HashMap<i32, i64> = db
        .rows::<(i32, i64)>(
            "SELECT `s`.`CategoryId`, COUNT(*) FROM `MediaItemCategories` AS `s` JOIN `Categories` AS `c` ON `c`.`Id` = `s`.`CategoryId` \
             WHERE `c`.`StationId` = ? GROUP BY `s`.`CategoryId`",
            &station,
        )
        .await?
        .into_iter()
        .collect();
    let parents: HashSet<i32> = db
        .rows::<i32>(
            "SELECT DISTINCT `ParentId` FROM `Categories` WHERE `StationId` = ? AND `ParentId` IS NOT NULL",
            &station,
        )
        .await?
        .into_iter()
        .collect();
    let mut clocks = db
        .rows::<(String, i32)>(
            "SELECT DISTINCT `c`.`Code`, `s`.`Source_CategoryId` FROM `ClockSlots` AS `s` JOIN `Clocks` AS `c` ON `c`.`Id` = `s`.`ClockId` \
             WHERE `c`.`StationId` = ? AND `s`.`Source_CategoryId` IS NOT NULL",
            &station,
        )
        .await?;
    // Source d'un cas d'un creneau Condition (contrat 1.30) : la categorie sert dans l'horloge au meme titre.
    clocks.extend(
        db.rows::<(String, i32)>(
            "SELECT DISTINCT `c`.`Code`, `b`.`Source_CategoryId` FROM `ClockSlotBranches` AS `b` JOIN `ClockSlots` AS `s` ON `s`.`Id` = `b`.`ClockSlotId` \
             JOIN `Clocks` AS `c` ON `c`.`Id` = `s`.`ClockId` WHERE `c`.`StationId` = ? AND `b`.`Source_CategoryId` IS NOT NULL",
            &station,
        )
        .await?,
    );
    let sequences = db
        .rows::<(String, i32)>(
            "SELECT DISTINCT `t`.`Code`, `s`.`Source_CategoryId` FROM `MusicTemplateSlots` AS `s` JOIN `MusicTemplates` AS `t` ON `t`.`Id` = `s`.`MusicTemplateId` \
             WHERE `t`.`StationId` = ? AND `s`.`Source_CategoryId` IS NOT NULL",
            &station,
        )
        .await?;
    let root_defaults: HashSet<i32> = db
        .rows::<i32>(
            "SELECT `DefaultCategoryId` FROM `ScanRoots` WHERE `StationId` = ? AND `DefaultCategoryId` IS NOT NULL",
            &station,
        )
        .await?
        .into_iter()
        .collect();

    let codes_using = |uses: &[(String, i32)], id: i32| {
        let mut codes: Vec<&str> = uses.iter().filter(|u| u.1 == id).map(|u| u.0.as_str()).collect();
        codes = distinct(&codes);
        codes.sort_by_cached_key(|c| text::upper(c));
        codes.join(", ")
    };
    let mut result = Blockers::new();
    for row in categories {
        let code = &row.code;
        let mut reasons = Vec::new();
        if let Some(n) = items.get(&row.id) {
            reasons.push(format!(
                "La catégorie {code} porte encore {n} élément(s) : déplacez-les ou supprimez-les d'abord."
            ));
        }
        if let Some(n) = secondary.get(&row.id) {
            reasons.push(format!(
                "La catégorie {code} porte encore {n} élément(s) en catégorie secondaire : retirez-les d'abord de cette catégorie."
            ));
        }
        if parents.contains(&row.id) {
            reasons.push(format!("La catégorie {code} a des sous-catégories : supprimez-les d'abord."));
        }
        let in_clocks = codes_using(&clocks, row.id);
        if !in_clocks.is_empty() {
            reasons.push(format!(
                "La catégorie {code} sert dans les horloges {in_clocks} : changez ces créneaux d'abord."
            ));
        }
        let in_sequences = codes_using(&sequences, row.id);
        if !in_sequences.is_empty() {
            reasons.push(format!(
                "La catégorie {code} sert dans les séquences {in_sequences} : changez ces créneaux d'abord."
            ));
        }
        if root_defaults.contains(&row.id) {
            reasons.push(format!(
                "La catégorie {code} est la catégorie par défaut d'une racine de scan : changez la racine d'abord."
            ));
        }
        if !reasons.is_empty() {
            result.insert(row.id, reasons);
        }
    }
    Ok(result)
}

// ------------------------------------------------------------------ dossiers virtuels

fn folder_dto(f: &VirtualFolder) -> VirtualFolderDto {
    VirtualFolderDto {
        id: f.id,
        station_id: f.station_id,
        parent_id: f.parent_id,
        name: f.name.clone(),
        path: f.path.clone(),
    }
}

fn applied(folders: &[Tracked<VirtualFolder>], id: i32) -> VirtualFolderMoveResultDto {
    VirtualFolderMoveResultDto {
        applied: true,
        folder: folders.iter().find(|f| f.id == id).map(|f| folder_dto(f)),
        confirm_question: None,
        confirm_detail: None,
    }
}

fn unknown_folder(id: i32) -> CoreError {
    CoreError::argument(format!("Dossier n° {id} inconnu pour cette station."))
}

fn folder_write_refused(error: CoreError) -> CoreError {
    match error {
        CoreError::Db(error) if is_refused_write(&error) => CoreError::invalid(MediaAdminService::FOLDER_WRITE_REFUSED),
        error => error,
    }
}

/// Prend le verrou d'ecriture des dossiers de la station pour la transaction en cours : sous MariaDB, verrou des lignes de ses dossiers (UPDATE sans effet) ;
/// sous SQLite, verrou d'ecriture de la base. Deux deplacements ou creations concurrents s'executent l'un apres l'autre, et le second relit ce que le
/// premier a ecrit (deux deplacements croises A→B et B→A faisaient une boucle de parents).
async fn lock_folders(db: &mut RadioDbContext, station_id: i32) -> std::result::Result<u64, DbError> {
    db.query::<VirtualFolder>()
        .filter("`StationId` = ?", params![station_id])
        .update("`SortOrder` = `SortOrder`", params![])
        .await
}

struct MovePlan {
    name: String,
    parent: Option<(i32, String)>,
    old_parent_id: Option<i32>,
    already_there: bool,
    /// Le dossier d'abord, puis ses descendants par niveau, avec leur nouveau chemin.
    paths: IndexMap<i32, String>,
}

/// Ce que deviendrait le sous-arbre ; `None` si le dossier est inconnu.
fn plan_move(folders: &[Tracked<VirtualFolder>], id: i32, parent_id: Option<i32>) -> Result<Option<MovePlan>> {
    let by_id: HashMap<i32, &VirtualFolder> = folders.iter().map(|f| (f.id, &**f)).collect();
    let Some(row) = by_id.get(&id) else { return Ok(None) };
    let parent = match parent_id {
        Some(p) => Some(*by_id.get(&p).ok_or_else(|| unknown_folder(p))?),
        None => None,
    };
    if virtual_folder_move_rules::is_inside_itself(id, parent_id, |f| by_id.get(&f)?.parent_id) {
        return Err(CoreError::invalid(virtual_folder_move_rules::into_itself(&row.name)));
    }
    let mut plan = MovePlan {
        name: row.name.clone(),
        parent: parent.map(|p| (p.id, p.name.clone())),
        old_parent_id: row.parent_id,
        already_there: row.parent_id == parent_id,
        paths: IndexMap::new(),
    };
    if plan.already_there {
        return Ok(Some(plan));
    }
    // Sous-arbre par parent_id (une boucle deja en base ne fait pas tourner en rond).
    let mut children: HashMap<i32, Vec<&VirtualFolder>> = HashMap::new();
    for f in folders {
        if let Some(p) = f.parent_id {
            children.entry(p).or_default().push(f);
        }
    }
    let base = parent.map_or("", |p| p.path.trim_end_matches('/'));
    let new_path = format!("{base}/{}", row.name);
    plan.paths.insert(id, new_path.clone());
    let mut at = 0;
    while let Some((&folder, path)) = plan.paths.get_index(at) {
        let path = path.clone();
        for c in children.get(&folder).into_iter().flatten() {
            plan.paths.entry(c.id).or_insert_with(|| format!("{path}/{}", c.name));
        }
        at += 1;
    }
    if folders
        .iter()
        .any(|f| !plan.paths.contains_key(&f.id) && eq_ignore_case(&f.path, &new_path))
    {
        let place = parent.map_or("la racine des dossiers".to_owned(), |p| format!("« {} »", p.name));
        return Err(CoreError::invalid(format!("Le dossier « {} » existe déjà dans {place}.", row.name)));
    }
    Ok(Some(plan))
}

/// Question a poser avant de deplacer un dossier qui contient des elements : une horloge ou une sequence qui tire dans un de ses anciens ou de ses nouveaux
/// dossiers ancetres (une source de dossier prend son sous-arbre) tirera dans un autre ensemble ; `None` s'il n'y en a pas. Les sources qui tirent dans le
/// dossier deplace ou un de ses sous-dossiers ne changent pas. Meme forme que la confirmation d'un rangement d'elements.
async fn folder_move_question(
    db: &mut RadioDbContext,
    station_id: i32,
    folders: &[Tracked<VirtualFolder>],
    plan: &MovePlan,
) -> std::result::Result<Option<(String, String)>, DbError> {
    let ancestors = |start: Option<i32>| {
        let mut found: IndexMap<i32, &str> = IndexMap::new();
        let mut at = start;
        while let Some(f) = at.and_then(|id| folders.iter().find(|f| f.id == id))
            && found.insert(f.id, &f.name).is_none()
        {
            at = f.parent_id;
        }
        found
    };
    let old = ancestors(plan.old_parent_id);
    let new = ancestors(plan.parent.as_ref().map(|p| p.0));
    // Un ancetre commun (deplacement entre deux freres, sous leur parent) garde tout son sous-arbre : il ne change pas.
    let affected: HashSet<i32> = old
        .keys()
        .filter(|id| !new.contains_key(*id))
        .chain(new.keys().filter(|id| !old.contains_key(*id)))
        .copied()
        .collect();
    if affected.is_empty() {
        return Ok(None);
    }
    let members = db
        .scalar::<i64>(
            "SELECT COUNT(DISTINCT `v`.`MediaItemId`) FROM `VirtualFolderItems` AS `v` JOIN `MediaItems` AS `m` ON `m`.`Id` = `v`.`MediaItemId` \
             WHERE `v`.`VirtualFolderId` IN ? AND `m`.`IsEnabled` = ? AND NOT `m`.`IsMissing`",
            &params![list(plan.paths.keys().copied()), true],
        )
        .await?
        .unwrap_or(0);
    if members == 0 {
        return Ok(None);
    }

    let pulls = |folder: Option<i32>| folder.is_some_and(|f| affected.contains(&f));
    let mut owners = HashSet::new();
    let clocks = db
        .query::<Clock>()
        .filter("`StationId` = ?", params![station_id])
        .include()
        .to_list()
        .await?;
    for clock in clocks {
        let mut slots = clock.slots.iter();
        if slots.any(|s| pulls(s.source.virtual_folder_id) || s.branches.iter().any(|b| pulls(b.source.virtual_folder_id))) {
            owners.insert(format!("l'horloge {}", clock.code));
        }
    }
    let sequences = db
        .query::<MusicTemplate>()
        .filter("`StationId` = ?", params![station_id])
        .include()
        .to_list()
        .await?;
    for sequence in sequences {
        if sequence.slots.iter().any(|s| pulls(s.source.virtual_folder_id)) {
            owners.insert(format!("la séquence {}", sequence.code));
        }
    }
    if owners.is_empty() {
        return Ok(None);
    }

    let mut owners: Vec<String> = owners.into_iter().collect();
    owners.sort_by(|a, b| text::cmp_ordinal(a, b));
    let who = if owners.len() > 3 {
        let more = owners.len() - 3;
        format!("{} et {more} autre{}", owners[..3].join(", "), if more > 1 { "s" } else { "" })
    } else {
        owners.join(", ")
    };
    let one = members == 1;
    let what = if one {
        "son élément".to_owned()
    } else {
        format!("ses {members} éléments")
    };
    let plural = if one { "" } else { "nt" };
    let from = old.first().map(|(_, name)| format!("quitte{plural} « {name} »"));
    let to = new.first().map(|(_, name)| format!("entre{plural} dans « {name} »"));
    let moves: Vec<String> = [from, to].into_iter().flatten().collect();
    let place = match &plan.parent {
        Some((_, name)) => format!("dans « {name} »"),
        None => "à la racine des dossiers".to_owned(),
    };
    Ok(Some((
        format!("Déplacer le dossier « {} » {place} ?", plan.name),
        format!(
            "Ce que tire {who} change : {what} {} (un dossier tiré compte ses sous-dossiers). Les fichiers ne bougent pas ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.",
            moves.join(" et ")
        ),
    )))
}

// ------------------------------------------------------------------ racines de scan

fn root_info(r: ScanRoot, category_code: Option<String>) -> ScanRootInfo {
    ScanRootInfo {
        id: r.id,
        path: r.path,
        recursive: r.recursive,
        is_enabled: r.is_enabled,
        default_kind: r.default_kind,
        default_category_id: r.default_category_id,
        default_category_code: category_code,
        last_scan_at_utc: r.last_scan_at,
    }
}

fn same_text_path(a: &str, b: &str) -> bool {
    if cfg!(windows) { eq_ignore_case(a, b) } else { a == b }
}

fn starts_with(path: &str, prefix: &str) -> bool {
    path.get(..prefix.len()).is_some_and(|start| same_text_path(start, prefix))
}

/// `Path.TrimEndingDirectorySeparator` : la racine du disque garde sa barre.
fn trim_end_separator(path: &str) -> &str {
    match path.strip_suffix(std::path::is_separator) {
        Some(shorter) if !shorter.is_empty() && !shorter.ends_with(':') => shorter,
        _ => path,
    }
}

fn with_separator(path: &str) -> String {
    if path.ends_with(std::path::is_separator) {
        path.to_owned()
    } else {
        format!("{path}{}", std::path::MAIN_SEPARATOR)
    }
}

/// Isolation des stations (ADR-0049) : une racine ne peut pas etre celle d'une autre station, ni couvrir des fichiers deja indexes par une autre station (elle
/// les indexerait une seconde fois, et le scan de l'autre station les sauterait). Une racine rangee sous celle d'une autre station reste permise tant qu'elle
/// ne contient aucun de ses fichiers (dossier par station sous la mediatheque partagee) : le scan de l'autre station saute alors ce dossier. `None` si la
/// racine convient, sinon le message du refus.
async fn isolation_error(db: &mut RadioDbContext, station_id: i32, full: &str) -> std::result::Result<Option<String>, DbError> {
    let others = db
        .query::<ScanRoot>()
        .filter("`StationId` <> ?", params![station_id])
        .columns::<(String, i32)>("`Path`, `StationId`")
        .await?;
    if let Some((_, other)) = others.iter().find(|o| same_text_path(trim_end_separator(&o.0), full)) {
        let code = code_of(db, *other).await?;
        return Ok(Some(format!(
            "La racine {full} est déjà celle d'une autre station ({code}) : chaque station a ses propres dossiers."
        )));
    }
    let prefix = with_separator(full);
    // LIKE ignore la casse : la base refait une comparaison exacte, pour qu'un dossier de meme nom a la casse pres ne cache pas un vrai conflit.
    let exact = if db.is_mysql() {
        "BINARY LEFT(`FilePath`, ?) = BINARY ?"
    } else {
        "SUBSTR(`FilePath`, 1, ?) = ?"
    };
    let foreign = db
        .query::<MediaItem>()
        .filter("`StationId` <> ?", params![station_id])
        .filter(
            format!("`FilePath` LIKE ? {}", like::ESCAPE),
            params![format!("{}%", like::escape(&prefix))],
        )
        .filter_if(!cfg!(windows), exact, params![prefix.chars().count() as i64, &prefix])
        .column::<i32>("`StationId`")
        .await?;
    let Some(foreign) = foreign else { return Ok(None) };
    let code = code_of(db, foreign).await?;
    Ok(Some(format!(
        "Le dossier {full} contient déjà des fichiers de la station {code} : choisissez un dossier propre à cette station."
    )))
}

async fn code_of(db: &mut RadioDbContext, station_id: i32) -> std::result::Result<String, DbError> {
    let code = db
        .query::<Station>()
        .filter("`Id` = ?", params![station_id])
        .column::<String>("`Code`")
        .await?;
    Ok(code.unwrap_or_else(|| format!("#{station_id}")))
}
