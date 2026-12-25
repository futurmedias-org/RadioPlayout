//! Porte de `MediaLibraryService.cs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use radio_contracts::{
    DateTime, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaCategoryRefusalDto, MediaDetailDto,
    MediaHistoryDto, MediaHistoryEntryDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto, MediaMoveUndoGroupDto, MediaPageDto,
    MediaQueryDto, MediaSearchRequest, MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest, media_category_rules, media_delete_rules,
    media_move_rules, sync_domains, text, week_masks,
};
use radio_server_data::{
    AsRunEntry, Category, Clock, DbError, MediaItem, MediaItemCategory, MusicTemplate, RadioDb, RadioDbContext, SyncBatch, VirtualFolder,
    VirtualFolderItem, is_refused_write, list, media_search, normalize_search_text, params, sync_versions, transaction,
};
use radio_server_encoders::BoxFuture;

use crate::error::{CoreError, Result};
use crate::support::{DAY_MS, count32, distinct};

type DbResult<T> = std::result::Result<T, DbError>;

/// Au plus autant d'identifiants par requete : la liste passe dans un IN, le deplacement entier reste une seule transaction.
pub(crate) const MOVE_CHUNK: usize = 1000;

/// Element present, actif et de la station ; les tables s'appellent `m` et `s`.
const LIVE_SECONDARY: &str = "FROM `MediaItemCategories` AS `s` JOIN `MediaItems` AS `m` ON `m`.`Id` = `s`.`MediaItemId` \
     WHERE `m`.`StationId` = ? AND NOT `m`.`IsMissing` AND `m`.`IsEnabled`";
/// L'element a au moins une autre categorie secondaire.
const HAS_ANOTHER_SECONDARY: &str = "EXISTS (SELECT 1 FROM `MediaItemCategories` AS `o` WHERE `o`.`MediaItemId` = `s`.`MediaItemId` AND `o`.`CategoryId` <> `s`.`CategoryId`)";

/// Tests : appele juste avant l'insertion des categories secondaires, dans la transaction (simule un ajout simultane du meme couple).
pub type BeforeSecondaryInsert = Arc<dyn for<'c> Fn(&'c mut RadioDbContext, &'c [i64]) -> BoxFuture<'c, ()> + Send + Sync>;

/// Mediatheque vue du client : arbre de navigation avec compteurs (categories, dossiers virtuels, types, filtres speciaux), pages de resultats tries,
/// fiche complete, historique de diffusion et mise a jour des metadonnees (auditee par l'API). Les champs venant du scan (fichier, format, analyse,
/// marqueurs automatiques) ne sont jamais modifies ici.
#[derive(Clone)]
pub struct MediaLibraryService {
    db: RadioDb,
    before_secondary_insert: Option<BeforeSecondaryInsert>,
}

/// Ce qu'un classement en lot a change.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CategoryAssignment {
    pub moved: i32,
    pub kind_changed: i32,
    /// Categories secondaires retirees parce que la nouvelle nature ne les admet plus.
    pub secondary_removed: i32,
}

/// Fiche et ce qui la decrit dans d'autres tables.
pub(crate) struct ItemWithLinks<'a> {
    pub item: &'a MediaItem,
    pub category_name: Option<String>,
    pub secondary: &'a [MediaItemCategory],
    /// Chemins des dossiers virtuels.
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, Copy)]
struct MoveItem {
    id: i64,
    category_id: Option<i32>,
    kind: ItemKind,
    is_live: bool,
}

/// Destination d'un deplacement, verifiee : de cette station.
#[derive(Default)]
struct Destination {
    category: Option<Category>,
    folder: Option<VirtualFolder>,
    from_folder: Option<VirtualFolder>,
}

/// Source de tirage d'une horloge ou d'une sequence.
struct SourceUse {
    category_id: Option<i32>,
    folder_id: Option<i32>,
    owner: String,
}

impl MediaLibraryService {
    pub fn new(db: &RadioDb) -> Self {
        MediaLibraryService {
            db: db.clone(),
            before_secondary_insert: None,
        }
    }

    #[cfg(feature = "testing")]
    pub fn set_before_secondary_insert(&mut self, hook: BeforeSecondaryInsert) {
        self.before_secondary_insert = Some(hook);
    }

    pub async fn tree(&self, station_id: i32) -> DbResult<MediaTreeDto> {
        let mut db = self.db.context();
        let now = DateTime::utc_now();
        let by_kind: HashMap<i32, i32> = db
            .rows::<(i32, i32)>(
                "SELECT `Kind`, COUNT(*) FROM `MediaItems` WHERE `StationId` = ? AND NOT `IsMissing` AND `IsEnabled` GROUP BY `Kind`",
                &params![station_id],
            )
            .await?
            .into_iter()
            .collect();
        let total = by_kind.values().sum();
        let by_category = live_by_category(&mut db, station_id).await?;
        let by_folder: HashMap<i32, i32> = db
            .rows::<(i32, i32)>(
                "SELECT `f`.`VirtualFolderId`, COUNT(*) FROM `VirtualFolderItems` AS `f` JOIN `MediaItems` AS `m` ON `m`.`Id` = `f`.`MediaItemId` \
                 WHERE `m`.`StationId` = ? AND NOT `m`.`IsMissing` AND `m`.`IsEnabled` GROUP BY `f`.`VirtualFolderId`",
                &params![station_id],
            )
            .await?
            .into_iter()
            .collect();
        let categories = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`SortOrder`, `Name`")
            .to_list()
            .await?;
        let folders = db
            .query::<VirtualFolder>()
            .filter("`StationId` = ?", params![station_id])
            .order_by("`SortOrder`, `Name`")
            .to_list()
            .await?;
        let mut counts = [0; 5];
        for (count, (sql, extra)) in counts.iter_mut().zip([
            ("`IsMissing`", params![]),
            ("NOT `IsEnabled` AND NOT `IsMissing`", params![]),
            ("NOT `IsEnabled`", params![]),
            ("`EndDate` < ?", params![now]),
            ("`AddedAt` >= ? AND NOT `IsMissing`", params![now.add_ms(-7 * DAY_MS)]),
        ]) {
            let found = db
                .query::<MediaItem>()
                .filter("`StationId` = ?", params![station_id])
                .filter(sql, extra)
                .count()
                .await?;
            *count = count32(found);
        }
        let [missing, disabled, trash, expired, recent] = counts;

        let node = |key: &str, parent: Option<&str>, label: &str, count: i32, filter: Option<&str>| MediaTreeNodeDto {
            key: key.to_owned(),
            parent_key: parent.map(str::to_owned),
            label: label.to_owned(),
            count,
            filter: filter.map(str::to_owned),
            ..Default::default()
        };
        let mut nodes = vec![
            node("all", None, "Tout", total, Some("live")),
            node("categories", None, "Catégories", by_category.values().sum(), None),
        ];
        // Les compteurs de categories remontent aux parents (une categorie parente compte ses enfants).
        let mut totals: HashMap<i32, i32> = categories
            .iter()
            .map(|c| (c.id, by_category.get(&c.id).copied().unwrap_or(0)))
            .collect();
        let parents: HashMap<i32, Option<i32>> = categories.iter().map(|c| (c.id, c.parent_id)).collect();
        let mut deepest_first: Vec<&Category> = categories.iter().collect();
        deepest_first.sort_by_key(|c| std::cmp::Reverse(depth(c.id, &parents)));
        for c in deepest_first {
            let own = totals[&c.id];
            if let Some(parent) = c.parent_id.and_then(|p| totals.get_mut(&p)) {
                *parent += own;
            }
        }
        // Categories secondaires (contrat 1.33) : titres d'autres categories qui sont aussi dans celle-ci ou ses sous-categories, chacun compte une fois.
        // Regroupement en base : par couple (categorie secondaire, categorie principale) pour les titres qui n'ont qu'une categorie secondaire ; seuls
        // les titres qui en ont plusieurs (a ne pas compter deux fois dans un meme sous-arbre) sont lus ligne a ligne.
        let grouped = db
            .rows::<(i32, Option<i32>, i32)>(
                &format!(
                    "SELECT `s`.`CategoryId`, `m`.`CategoryId`, COUNT(*) {LIVE_SECONDARY} AND NOT {HAS_ANOTHER_SECONDARY} \
                     GROUP BY `s`.`CategoryId`, `m`.`CategoryId`"
                ),
                &params![station_id],
            )
            .await?;
        let multiple = db
            .rows::<(i64, i32, Option<i32>)>(
                &format!("SELECT `s`.`MediaItemId`, `s`.`CategoryId`, `m`.`CategoryId` {LIVE_SECONDARY} AND {HAS_ANOTHER_SECONDARY}"),
                &params![station_id],
            )
            .await?;
        let links: Vec<(i32, Option<i32>)> = categories.iter().map(|c| (c.id, c.parent_id)).collect();
        let secondary_count = |id: i32| {
            if grouped.is_empty() && multiple.is_empty() {
                return 0;
            }
            let subtree: HashSet<i32> = Self::self_and_descendants(id, &links).into_iter().collect();
            let counted =
                |category: i32, primary: Option<i32>| subtree.contains(&category) && primary.is_none_or(|p| !subtree.contains(&p));
            let once: i32 = grouped.iter().filter(|(c, p, _)| counted(*c, *p)).map(|(_, _, count)| count).sum();
            let several: HashSet<i64> = multiple
                .iter()
                .filter(|(_, c, p)| counted(*c, *p))
                .map(|(item, _, _)| *item)
                .collect();
            once + several.len() as i32
        };
        for c in &categories {
            // Sans `kind` : sur un noeud, il filtre la liste (noeuds « kind:… ») ; or un dossier montre tout ce qu'il compte, quelle que soit la nature de
            // chaque element.
            nodes.push(MediaTreeNodeDto {
                key: format!("cat:{}", c.id),
                parent_key: Some(c.parent_id.map_or_else(|| "categories".to_owned(), |p| format!("cat:{p}"))),
                label: format!("{} · {}", c.code, c.name),
                count: totals[&c.id],
                category_id: Some(c.id),
                color: c.color.clone(),
                secondary_count: secondary_count(c.id),
                ..Default::default()
            });
        }
        if !folders.is_empty() {
            nodes.push(node("folders", None, "Dossiers", by_folder.values().sum(), None));
            nodes.extend(folders.iter().map(|f| MediaTreeNodeDto {
                key: format!("fol:{}", f.id),
                parent_key: Some(f.parent_id.map_or_else(|| "folders".to_owned(), |p| format!("fol:{p}"))),
                label: f.name.clone(),
                count: by_folder.get(&f.id).copied().unwrap_or(0),
                folder_id: Some(f.id),
                ..Default::default()
            }));
        }
        nodes.push(node("kinds", None, "Types", total, None));
        for &kind in ItemKind::ALL {
            if let Some(&count) = by_kind.get(&kind.value()) {
                nodes.push(MediaTreeNodeDto {
                    kind: Some(kind),
                    ..node(
                        &format!("kind:{}", kind.name().unwrap_or_default()),
                        Some("kinds"),
                        Self::kind_label(kind),
                        count,
                        None,
                    )
                });
            }
        }
        let special = Some("special");
        nodes.push(node("special", None, "États", missing + disabled + expired + recent, None));
        nodes.push(node("recent", special, "Ajoutés depuis 7 jours", recent, Some("recent")));
        nodes.push(node("missing", special, "Fichiers manquants", missing, Some("missing")));
        nodes.push(node("disabled", special, "Hors diffusion", disabled, Some("disabled")));
        nodes.push(node("expired", special, "Périmés (date de fin passée)", expired, Some("expired")));
        // Toutes les fiches hors diffusion, fichier present ou non : l'ancienne corbeille (ADR-0035), que les postes de moins de 1.24 montrent encore sous ce
        // nom ; un poste 1.24 en fait le filtre « Hors diffusion », visible seulement s'il en reste. « Hors diffusion » (etats) reste le sous-ensemble dont
        // le fichier est la.
        nodes.push(node("trash", None, "Hors diffusion (ancienne corbeille)", trash, Some("trash")));
        Ok(MediaTreeDto { station_id, total, nodes })
    }

    /// La categorie et toutes ses sous-categories (parcours en largeur, boucle de parents sans effet).
    pub fn self_and_descendants(root: i32, categories: &[(i32, Option<i32>)]) -> Vec<i32> {
        let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
        for &(id, parent) in categories {
            if let Some(parent) = parent.filter(|&p| p != id) {
                children.entry(parent).or_default().push(id);
            }
        }
        let mut result = IndexSet::from([root]);
        let mut next = 0;
        while let Some(id) = result.get_index(next) {
            let found = children.remove(id).unwrap_or_default();
            result.extend(found);
            next += 1;
        }
        result.into_iter().collect()
    }

    pub fn kind_label(kind: ItemKind) -> &'static str {
        match kind {
            ItemKind::Music => "Musique",
            ItemKind::Jingle => "Jingles",
            ItemKind::Id => "Identifiants",
            ItemKind::Sweeper => "Virgules sonores",
            ItemKind::Ad => "Publicité",
            ItemKind::News => "Info",
            ItemKind::Voicetrack => "Voice tracks",
            ItemKind::Bed => "Tapis",
            _ => "Autres",
        }
    }

    pub async fn page(&self, station_id: i32, q: &MediaQueryDto) -> DbResult<MediaPageDto> {
        let mut db = self.db.context();
        // Une categorie montre aussi ses sous-categories, comme son compteur dans l'arbre (par exemple une categorie « BRUITAGES » migree de mAirList et ses
        // sous-dossiers).
        let mut category_ids = None;
        if let Some(root) = q.category_id {
            let links = db
                .query::<Category>()
                .filter("`StationId` = ?", params![station_id])
                .columns::<(i32, Option<i32>)>("`Id`, `ParentId`")
                .await?;
            category_ids = Some(Self::self_and_descendants(root, &links)).filter(|ids| ids.len() > 1);
        }
        // Comme les compteurs de l'arbre : tout ce qui est present et actif, quelle que soit sa periode de diffusion. Un element perime ou a venir reste
        // visible dans son dossier (le poste l'ecrit sur la ligne) ; c'est le tirage qui respecte les dates, pas la mediatheque.
        let request = MediaSearchRequest {
            station_id,
            text: q.text.clone(),
            kind: q.kind,
            category_id: q.category_id,
            virtual_folder_id: q.folder_id,
            include_expired: true,
            order_by: q.order_by.clone(),
            descending: q.descending,
            skip: q.skip.max(0),
            take: q.take.clamp(1, 500),
            filter: q.filter.clone().filter(|f| f != "live"),
            category_ids,
            include_secondary: q.include_secondary,
            ..Default::default()
        };
        page_of(&mut db, &request).await
    }

    /// Recherche multi-criteres (annees, nature, categories, texte, filtre special), avec le total sans pagination : jamais toute la mediatheque d'un coup
    /// (1 000 lignes au plus par page).
    pub async fn search(&self, request: &MediaSearchRequest) -> DbResult<MediaPageDto> {
        let request = MediaSearchRequest {
            skip: request.skip.max(0),
            take: request.take.clamp(1, 1000),
            ..request.clone()
        };
        page_of(&mut self.db.context(), &request).await
    }

    pub async fn detail(&self, id: i64) -> DbResult<Option<MediaDetailDto>> {
        let mut db = self.db.context();
        let Some(item) = db.query::<MediaItem>().filter("`Id` = ?", params![id]).first().await? else {
            return Ok(None);
        };
        let secondary = secondary_of(&mut db, id).await?;
        detail_of(&mut db, &item, &secondary).await.map(Some)
    }

    pub async fn history(&self, id: i64, take: i32) -> DbResult<Option<MediaHistoryDto>> {
        let mut db = self.db.context();
        let found = db
            .query::<MediaItem>()
            .filter("`Id` = ?", params![id])
            .columns::<(i32, Option<DateTime>)>("`PlayCount`, `LastPlayedAt`")
            .await?;
        let Some(&(play_count, last_played_at_utc)) = found.first() else {
            return Ok(None);
        };
        let now = DateTime::utc_now();
        let mut since = [0; 2];
        for (count, days) in since.iter_mut().zip([7, 30]) {
            let found = db
                .query::<AsRunEntry>()
                .filter("`MediaItemId` = ? AND `StartedAtUtc` >= ?", params![id, now.add_ms(-days * DAY_MS)]);
            *count = count32(found.count().await?);
        }
        let entries = db
            .query::<AsRunEntry>()
            .filter("`MediaItemId` = ?", params![id])
            .order_by("`StartedAtUtc` DESC")
            .take(take.clamp(1, 500).into())
            .columns::<(DateTime, Option<DateTime>, i32, String, String, Option<String>)>(
                "`StartedAtUtc`, `EndedAtUtc`, `PlayedMs`, `Source`, `HolderName`, `Note`",
            )
            .await?
            .into_iter()
            .map(
                |(started_at_utc, ended_at_utc, played_ms, source, holder_name, note)| MediaHistoryEntryDto {
                    started_at_utc,
                    ended_at_utc,
                    played_ms,
                    source,
                    holder_name,
                    note,
                },
            )
            .collect();
        Ok(Some(MediaHistoryDto {
            media_item_id: id,
            play_count,
            last_played_at_utc,
            last7_days: since[0],
            last30_days: since[1],
            entries,
        }))
    }

    /// Met a jour les metadonnees editables ; [`CoreError::Argument`] si la fiche est incoherente (titre vide, categorie d'une autre station).
    pub async fn update(&self, id: i64, r: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        check_update(r)?;
        let mut db = self.db.context();
        let Some(mut m) = db.query::<MediaItem>().filter("`Id` = ?", params![id]).tracked_first().await? else {
            return Err(CoreError::Argument(format!("Élément #{id} introuvable")));
        };
        if let Some(category_id) = r.category_id {
            let station = db
                .query::<Category>()
                .filter("`Id` = ?", params![category_id])
                .column::<i32>("`StationId`")
                .await?;
            match station {
                None => return Err(CoreError::argument("Catégorie inconnue")),
                Some(station) if station != m.station_id => return Err(CoreError::argument("Catégorie d'une autre station")),
                Some(_) => {}
            }
        }
        m.title = r.title.trim().to_owned();
        m.artist = r.artist.trim().to_owned();
        m.album = clean(&r.album);
        m.album_artist = clean(&r.album_artist);
        m.year = r.year;
        m.genre = clean(&r.genre);
        m.label = clean(&r.label);
        m.publisher = clean(&r.publisher);
        m.author = clean(&r.author);
        m.composer = clean(&r.composer);
        m.isrc = clean(&r.isrc).map(|s| text::upper(&s));
        m.language = clean(&r.language);
        m.bpm = r.bpm;
        m.mood = clean(&r.mood);
        m.energy = r.energy;
        m.comment = clean(&r.comment);
        m.kind = r.kind;
        m.category_id = r.category_id;
        m.is_enabled = r.is_enabled;
        m.start_date = r.start_date;
        m.end_date = r.end_date;
        // Categories secondaires (contrat 1.33) : la demande n'en parle pas (un poste plus ancien ne les connait pas, un recent passe par
        // POST S/media/categories), elles restent ; seule celle qui devient principale en sort (jamais les deux a la fois). La nature a pu changer : celles
        // qu'elle n'admet plus partent aussi (la fiche rendue le montre).
        let secondary = secondary_of(&mut db, id).await?;
        let refused = incompatible(&mut db, m.kind, &secondary).await?;
        let (gone, kept): (Vec<_>, Vec<_>) = secondary
            .into_iter()
            .partition(|s| Some(s.category_id) == r.category_id || refused.contains(&s.category_id));
        m.daypart_hours_mask = r.daypart_hours_mask;
        m.daypart_days_mask = r.daypart_days_mask;
        m.gain_override_db = r.gain_override_db;
        m.week_mask = week_masks::normalize(r.week_mask.as_deref()).map(str::to_owned);
        m.search_text = normalize_search_text(&[Some(&m.artist), Some(&m.title), m.album.as_deref(), m.album_artist.as_deref()]);
        m.updated_at = DateTime::utc_now();
        let mut save = db.save();
        save.update(&mut m).remove_range(&gone);
        save.commit().await?;
        Ok(detail_of(&mut db, &m, &kept).await?)
    }

    /// Classement en lot : range les elements donnes de la station dans une categorie ; avec `align_kind`, leur nature suit celle de la categorie (un jingle
    /// importe comme musique devient jingle en entrant dans JINGLE). Par paquets de 500, sans toucher aux autres champs. [`CoreError::Argument`] : categorie
    /// inconnue ou d'une autre station.
    pub async fn assign_category(&self, station_id: i32, ids: &[i64], category_id: i32, align_kind: bool) -> Result<CategoryAssignment> {
        let mut db = self.db.context();
        let Some(category) = category_of(&mut db, station_id, category_id).await? else {
            return Err(CoreError::Argument(format!("Catégorie #{category_id} inconnue pour cette station")));
        };
        let mut done = CategoryAssignment::default();
        for chunk in distinct(ids).chunks(500) {
            let mut items = db
                .query::<MediaItem>()
                .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                .tracked_list()
                .await?;
            let mut kind_changed = Vec::new();
            for m in &mut items {
                let mut changed = false;
                if m.category_id != Some(category.id) {
                    m.category_id = Some(category.id);
                    done.moved += 1;
                    changed = true;
                }
                if align_kind && m.kind != category.kind {
                    m.kind = category.kind;
                    done.kind_changed += 1;
                    changed = true;
                    kind_changed.push(m.id);
                }
                if changed {
                    m.updated_at = DateTime::utc_now();
                }
            }
            let mut save = db.save();
            save.update_range(&mut items);
            save.commit().await?;
            // Categorie secondaire devenue principale : jamais les deux a la fois.
            db.query::<MediaItemCategory>()
                .filter(
                    "`CategoryId` = ? AND `MediaItemId` IN ?",
                    params![category.id, list(items.iter().map(|m| m.id))],
                )
                .delete()
                .await?;
            // Nature alignee sur la categorie : les categories secondaires qu'elle n'admet plus partent.
            done.secondary_removed += drop_incompatible_secondary(&mut db, &kind_changed).await?;
        }
        Ok(done)
    }

    /// Ancienne corbeille (ADR-0035), gardee pour les postes de moins de 1.24 (DELETE S/media/{id}) : la fiche passe hors diffusion, le fichier reste en
    /// place ; l'element sort des tirages, de l'arbre et des pages par defaut, et n'apparait plus que sous le filtre « trash ». Plus rien d'autre ne
    /// l'appelle : supprimer, c'est [`MediaDeletionService`](crate::MediaDeletionService). Faux si l'element est inconnu ou deja hors diffusion.
    pub async fn trash(&self, id: i64) -> DbResult<bool> {
        self.set_enabled(id, false).await
    }

    /// Remet en diffusion une fiche hors diffusion (ancienne corbeille, migration). Faux si l'element est inconnu ou deja diffusable.
    pub async fn restore(&self, id: i64) -> DbResult<bool> {
        self.set_enabled(id, true).await
    }

    async fn set_enabled(&self, id: i64, enabled: bool) -> DbResult<bool> {
        let mut db = self.db.context();
        let found = db.query::<MediaItem>().filter("`Id` = ?", params![id]).tracked_first().await?;
        let Some(mut m) = found.filter(|m| m.is_enabled != enabled) else {
            return Ok(false);
        };
        m.is_enabled = enabled;
        m.updated_at = DateTime::utc_now();
        db.update(&mut m).await?;
        Ok(true)
    }

    // ------------------------------------------------------------------ ranger sans toucher aux fichiers (contrat 1.19, complement ADR-0035)

    /// Range des elements : nouvelle categorie (unique par element), entree dans un dossier virtuel, sortie d'un dossier virtuel. Un seul appel, une seule
    /// transaction, une seule version de synchronisation quel que soit le nombre d'elements. Le fichier ne bouge jamais et le scan ne repasse pas dessus (il ne
    /// fixe la categorie que d'un element nouveau). Les heures deja generees gardent leurs lignes : seule la prochaine generation tire autrement. Sans
    /// `confirmed`, un deplacement lourd ou qui viderait une source de la programmation n'ecrit rien et rend la question a poser. [`CoreError::Argument`] :
    /// demande invalide, destination inconnue de cette station.
    pub async fn move_items(&self, station_id: i32, r: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        let ids = distinct(&r.ids);
        if ids.is_empty() {
            return Err(CoreError::argument("Aucun élément à déplacer."));
        }
        if ids.len() > media_move_rules::MAX_ITEMS as usize {
            return Err(CoreError::Argument(format!(
                "{} éléments au plus par déplacement.",
                media_move_rules::MAX_ITEMS
            )));
        }
        if r.category_id.is_none() && r.folder_id.is_none() && r.from_folder_id.is_none() {
            return Err(CoreError::argument("Destination manquante : une catégorie ou un dossier."));
        }
        if r.folder_id.is_some() && r.folder_id == r.from_folder_id {
            return Err(CoreError::argument("Ces éléments sont déjà dans ce dossier."));
        }
        SyncBatch::run(&self.db, async {
            let mut db = self.db.context();
            let mut to = Destination::default();
            if let Some(id) = r.category_id {
                let found = category_of(&mut db, station_id, id).await?;
                to.category = Some(found.ok_or_else(|| CoreError::Argument(format!("Catégorie n° {id} inconnue pour cette station.")))?);
            }
            for (id, place) in [(r.folder_id, &mut to.folder), (r.from_folder_id, &mut to.from_folder)] {
                let Some(id) = id else { continue };
                let found = db
                    .query::<VirtualFolder>()
                    .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
                    .first()
                    .await?;
                *place = Some(found.ok_or_else(|| CoreError::Argument(format!("Dossier n° {id} inconnu pour cette station.")))?);
            }

            let mut items = Vec::with_capacity(ids.len());
            for chunk in ids.chunks(MOVE_CHUNK) {
                let rows = db
                    .query::<MediaItem>()
                    .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                    .columns::<(i64, Option<i32>, ItemKind, bool, bool)>("`Id`, `CategoryId`, `Kind`, `IsEnabled`, `IsMissing`")
                    .await?;
                items.extend(rows.into_iter().map(|(id, category_id, kind, enabled, missing)| MoveItem {
                    id,
                    category_id,
                    kind,
                    is_live: enabled && !missing,
                }));
            }
            let ignored = (ids.len() - items.len()) as i32;
            if items.is_empty() {
                return Ok(MediaMoveResultDto {
                    applied: true,
                    ignored,
                    ..Default::default()
                });
            }
            if !r.confirmed
                && let Some((question, detail)) = move_confirmation(&mut db, station_id, &items, &to).await?
            {
                return Ok(MediaMoveResultDto {
                    ignored,
                    confirm_question: Some(question),
                    confirm_detail: Some(detail),
                    ..Default::default()
                });
            }
            apply_move(&mut db, station_id, &items, ignored, &to).await
        })
        .await
    }

    /// Defait un deplacement : l'etat rendu par [`move_items`](Self::move_items), dans une seule transaction. Rien de ce qui appartient a une autre station
    /// n'est touche.
    pub async fn undo_move(&self, station_id: i32, undo: &MediaMoveUndoDto) -> Result<MediaMoveResultDto> {
        SyncBatch::run(&self.db, async {
            let mut db = self.db.context();
            let known: HashSet<i32> = db
                .query::<Category>()
                .filter("`StationId` = ?", params![station_id])
                .columns::<i32>("`Id`")
                .await?
                .into_iter()
                .collect();
            let cited = undo
                .categories
                .iter()
                .filter_map(|g| g.category_id)
                .chain(undo.secondary_category_id);
            if let Some(gone) = cited.into_iter().find(|c| !known.contains(c)) {
                return Err(CoreError::Argument(format!(
                    "La catégorie n° {gone} n'existe plus : le déplacement ne peut plus être annulé."
                )));
            }
            for id in [undo.folder_id, undo.from_folder_id].into_iter().flatten() {
                let folder = db
                    .query::<VirtualFolder>()
                    .filter("`Id` = ? AND `StationId` = ?", params![id, station_id]);
                if !folder.any().await? {
                    return Err(CoreError::Argument(format!(
                        "Le dossier n° {id} n'existe plus : le déplacement ne peut plus être annulé."
                    )));
                }
            }
            Ok(apply_undo(&mut db, station_id, undo).await?)
        })
        .await
    }

    // ------------------------------------------------------------------ categories secondaires (contrat 1.33, complement ADR-0006 du 2026-11-17)

    /// Ajoute des elements a une categorie secondaire, ou les en retire (`remove`), sans les deplacer : leur categorie principale, leur nature et leurs
    /// fichiers ne bougent pas. Refus nommes, rien d'ecrit pour eux : la categorie est leur principale, leur nature ne va pas avec elle
    /// ([`media_category_rules::can_also_belong`]), ou ils n'ont pas de categorie principale (ajout seulement). Une seule transaction, une seule version de
    /// synchronisation. Les heures deja generees ne changent pas : seule la prochaine generation tire autrement. [`CoreError::Argument`] : demande vide ou trop
    /// grande, categorie inconnue de cette station.
    pub async fn set_secondary_category(
        &self,
        station_id: i32,
        r: &MediaCategoryMembershipRequest,
    ) -> Result<MediaCategoryMembershipResultDto> {
        let ids = distinct(&r.ids);
        if ids.is_empty() {
            return Err(CoreError::argument("Aucun élément choisi."));
        }
        if ids.len() > media_category_rules::MAX_ITEMS as usize {
            return Err(CoreError::Argument(format!(
                "{} éléments au plus à la fois.",
                media_category_rules::MAX_ITEMS
            )));
        }
        SyncBatch::run(&self.db, async {
            let mut db = self.db.context();
            let Some(category) = category_of(&mut db, station_id, r.category_id).await? else {
                return Err(CoreError::Argument(format!(
                    "Catégorie n° {} inconnue pour cette station.",
                    r.category_id
                )));
            };
            let mut items = Vec::with_capacity(ids.len());
            for chunk in ids.chunks(MOVE_CHUNK) {
                let rows = db
                    .query::<MediaItem>()
                    .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                    .columns::<(i64, Option<i32>, ItemKind, String, String)>("`Id`, `CategoryId`, `Kind`, `Artist`, `Title`")
                    .await?;
                items.extend(rows);
            }
            let ignored = (ids.len() - items.len()) as i32;
            Ok(transaction!(db, {
                self.apply_secondary(&mut db, station_id, &category, &items, r.remove, ignored)
                    .await
            })?)
        })
        .await
    }

    async fn apply_secondary(
        &self,
        db: &mut RadioDbContext,
        station_id: i32,
        category: &Category,
        items: &[(i64, Option<i32>, ItemKind, String, String)],
        remove: bool,
        ignored: i32,
    ) -> DbResult<MediaCategoryMembershipResultDto> {
        let found: Vec<i64> = items.iter().map(|i| i.0).collect();
        let mut present = HashSet::new();
        for chunk in found.chunks(MOVE_CHUNK) {
            present.extend(secondary_members(db, category.id, chunk).await?);
        }
        let mut refused = Vec::new();
        let mut change = Vec::new();
        let mut unchanged = 0;
        for (id, primary, kind, artist, title) in items {
            let reason = if *primary == Some(category.id) {
                if remove {
                    media_category_rules::REFUSED_PRIMARY
                } else {
                    media_category_rules::REFUSED_ALREADY_PRIMARY
                }
            } else if present.contains(id) != remove {
                unchanged += 1;
                continue;
            } else if !remove && primary.is_none() {
                media_category_rules::REFUSED_NO_PRIMARY
            } else if !remove && !media_category_rules::can_also_belong(*kind, category.kind) {
                media_category_rules::REFUSED_KIND
            } else {
                change.push(*id);
                continue;
            };
            refused.push(MediaCategoryRefusalDto {
                id: *id,
                label: media_delete_rules::label(Some(artist), Some(title)),
                reason: reason.to_owned(),
            });
        }
        let now = DateTime::utc_now();
        let mut existed = HashSet::new();
        for chunk in change.chunks(MOVE_CHUNK) {
            if remove {
                db.query::<MediaItemCategory>()
                    .filter("`CategoryId` = ? AND `MediaItemId` IN ?", params![category.id, list(chunk)])
                    .delete()
                    .await?;
            } else {
                if let Some(hook) = &self.before_secondary_insert {
                    hook(db, chunk).await;
                }
                insert_secondary(db, category.id, chunk, now, &mut existed).await?;
            }
            db.query::<MediaItem>()
                .filter("`Id` IN ?", params![list(chunk)])
                .update("`UpdatedAt` = ?", params![now])
                .await?;
        }
        if !change.is_empty() {
            sync_versions::mark_changed(db, station_id, &[sync_domains::MEDIA]).await;
        }
        let changed = change.len();
        change.retain(|id| !existed.contains(id));
        Ok(MediaCategoryMembershipResultDto {
            changed: change.len() as i32,
            unchanged: unchanged + (changed - change.len()) as i32,
            ignored,
            refused,
            changed_ids: Some(change),
        })
    }
}

/// Insere un lot de categories secondaires. Un autre poste a pu ajouter le meme couple entre la lecture et l'ecriture : la ligne existe, c'est le resultat
/// voulu. L'enregistrement refuse revient a son point de depart, puis on reprend un par un, sans les lignes deja la (geste idempotent, jamais un 500).
/// `existed` : deja la, ni ajoutees par cette demande, ni a defaire par son annulation.
async fn insert_secondary(
    db: &mut RadioDbContext,
    category_id: i32,
    items: &[i64],
    now: DateTime,
    existed: &mut HashSet<i64>,
) -> DbResult<()> {
    let row = |media_item_id: i64| MediaItemCategory {
        media_item_id,
        category_id,
        added_at: now,
    };
    let mut rows: Vec<_> = items.iter().copied().map(row).collect();
    match db.add_range(&mut rows).await {
        Err(error) if is_refused_write(&error) => {}
        result => return result,
    }
    existed.extend(secondary_members(db, category_id, items).await?);
    for &id in items {
        if existed.contains(&id) {
            continue;
        }
        match db.add(&mut row(id)).await {
            Err(error) if is_refused_write(&error) => {
                existed.insert(id);
            }
            result => result?,
        }
    }
    Ok(())
}

async fn live_by_category(db: &mut RadioDbContext, station_id: i32) -> DbResult<HashMap<i32, i32>> {
    let rows = db
        .rows::<(i32, i32)>(
            "SELECT `CategoryId`, COUNT(*) FROM `MediaItems` WHERE `StationId` = ? AND NOT `IsMissing` AND `IsEnabled` AND `CategoryId` IS NOT NULL \
             GROUP BY `CategoryId`",
            &params![station_id],
        )
        .await?;
    Ok(rows.into_iter().collect())
}

fn depth(id: i32, parents: &HashMap<i32, Option<i32>>) -> i32 {
    let mut depth = 0;
    let mut current = parents.get(&id).copied();
    while let Some(Some(parent)) = current
        && depth < 16
    {
        depth += 1;
        current = parents.get(&parent).copied();
    }
    depth
}

async fn page_of(db: &mut RadioDbContext, request: &MediaSearchRequest) -> DbResult<MediaPageDto> {
    Ok(MediaPageDto {
        total: count32(media_search::count(db, request).await?),
        skip: request.skip,
        items: media_search::page_items(db, request).await?,
    })
}

async fn category_of(db: &mut RadioDbContext, station_id: i32, id: i32) -> DbResult<Option<Category>> {
    db.query::<Category>()
        .filter("`Id` = ? AND `StationId` = ?", params![id, station_id])
        .first()
        .await
}

/// Categories secondaires d'une fiche.
pub(crate) async fn secondary_of(db: &mut RadioDbContext, item: i64) -> DbResult<Vec<MediaItemCategory>> {
    db.query::<MediaItemCategory>()
        .filter("`MediaItemId` = ?", params![item])
        .order_by("`AddedAt`, `CategoryId`")
        .to_list()
        .await
}

/// Ceux de ces elements qui sont deja dans cette categorie secondaire.
async fn secondary_members(db: &mut RadioDbContext, category_id: i32, items: &[i64]) -> DbResult<Vec<i64>> {
    db.query::<MediaItemCategory>()
        .filter("`CategoryId` = ? AND `MediaItemId` IN ?", params![category_id, list(items)])
        .columns("`MediaItemId`")
        .await
}

/// La fiche complete : categorie principale, dossiers et categories secondaires relus.
pub(crate) async fn detail_of(db: &mut RadioDbContext, item: &MediaItem, secondary: &[MediaItemCategory]) -> DbResult<MediaDetailDto> {
    let mut category_name = None;
    if let Some(id) = item.category_id {
        category_name = db.query::<Category>().filter("`Id` = ?", params![id]).column("`Name`").await?;
    }
    let folders = db
        .rows::<String>(
            "SELECT `f`.`Path` FROM `VirtualFolderItems` AS `v` JOIN `VirtualFolders` AS `f` ON `f`.`Id` = `v`.`VirtualFolderId` WHERE `v`.`MediaItemId` = ? \
             ORDER BY `v`.`VirtualFolderId`",
            &params![item.id],
        )
        .await?;
    Ok(to_detail(ItemWithLinks {
        item,
        category_name,
        secondary,
        folders,
    }))
}

pub(crate) fn to_detail(links: ItemWithLinks<'_>) -> MediaDetailDto {
    let m = links.item;
    // Contrat 1.33 : categories secondaires dans l'ordre de leur ajout.
    let mut secondary: Vec<&MediaItemCategory> = links.secondary.iter().filter(|s| Some(s.category_id) != m.category_id).collect();
    secondary.sort_by_key(|s| (s.added_at.ticks(), s.category_id));
    MediaDetailDto {
        id: m.id,
        station_id: m.station_id,
        kind: m.kind,
        category_id: m.category_id,
        category_name: links.category_name,
        title: m.title.clone(),
        artist: m.artist.clone(),
        album: m.album.clone(),
        album_artist: m.album_artist.clone(),
        year: m.year,
        genre: m.genre.clone(),
        label: m.label.clone(),
        publisher: m.publisher.clone(),
        author: m.author.clone(),
        composer: m.composer.clone(),
        isrc: m.isrc.clone(),
        language: m.language.clone(),
        bpm: m.bpm,
        mood: m.mood.clone(),
        energy: m.energy,
        comment: m.comment.clone(),
        is_enabled: m.is_enabled,
        is_missing: m.is_missing,
        start_date: m.start_date,
        end_date: m.end_date,
        daypart_hours_mask: m.daypart_hours_mask,
        daypart_days_mask: m.daypart_days_mask,
        gain_override_db: m.gain_override_db,
        file_path: m.file_path.clone(),
        file_size: m.file_size,
        duration_ms: m.duration_ms,
        sample_rate: m.sample_rate,
        channels: m.channels,
        bitrate_kbps: m.bitrate_kbps,
        codec: m.codec.clone(),
        loudness_lufs: m.loudness_lufs,
        loudness_range_lu: m.loudness_range_lu,
        true_peak_dbtp: m.true_peak_dbtp,
        replay_gain_db: m.replay_gain_db,
        analyzed_at: m.analyzed_at,
        cues: m.effective_cues(),
        added_at: m.added_at,
        updated_at: m.updated_at,
        last_played_at: m.last_played_at,
        play_count: m.play_count,
        folders: links.folders.into_iter().filter(|f| !f.is_empty()).collect(),
        week_mask: m.week_mask.clone(),
        secondary_category_ids: Some(secondary.into_iter().map(|s| s.category_id).collect()),
    }
}

fn check_update(r: &MediaUpdateRequest) -> Result<()> {
    let outside = |value: Option<i32>, min: i32, max: i32| value.is_some_and(|v| !(min..=max).contains(&v));
    let problem = if text::is_blank(Some(&r.title)) {
        "Le titre est obligatoire"
    } else if outside(r.year, 1900, 2100) {
        "Année hors limites"
    } else if outside(r.bpm, 20, 400) {
        "BPM hors limites (20 à 400)"
    } else if outside(r.energy, 0, 10) {
        "Énergie entre 0 et 10"
    } else if r.gain_override_db.is_some_and(|g| !(-24.0..=12.0).contains(&g)) {
        "Gain forcé entre -24 et +12 dB"
    } else if r.start_date.zip(r.end_date).is_some_and(|(start, end)| end < start) {
        "La date de fin précède la date de début"
    } else if !week_masks::is_valid(r.week_mask.as_deref()) {
        "Masque de diffusion : 168 caractères 0 ou 1 (7 jours × 24 heures)"
    } else if r.week_mask.as_deref().is_some_and(|mask| mask.bytes().all(|c| c == b'0')) {
        "Masque de diffusion : au moins une heure diffusable"
    } else {
        return Ok(());
    };
    Err(CoreError::argument(problem))
}

/// Retire, pour ces elements, les categories secondaires que leur nature actuelle n'admet plus ([`media_category_rules::can_also_belong`]) : un titre devenu
/// jingle ne reste pas dans une categorie de musique. A appeler une fois la nouvelle nature ecrite. Rend le nombre de lignes retirees.
pub(crate) async fn drop_incompatible_secondary(db: &mut RadioDbContext, ids: &[i64]) -> DbResult<i32> {
    let mut removed = 0;
    for chunk in distinct(ids).chunks(MOVE_CHUNK) {
        let rows = db
            .rows::<(i64, i32, ItemKind, ItemKind)>(
                "SELECT `s`.`MediaItemId`, `s`.`CategoryId`, `m`.`Kind`, `c`.`Kind` FROM `MediaItemCategories` AS `s` \
                 JOIN `MediaItems` AS `m` ON `m`.`Id` = `s`.`MediaItemId` JOIN `Categories` AS `c` ON `c`.`Id` = `s`.`CategoryId` \
                 WHERE `s`.`MediaItemId` IN ?",
                &params![list(chunk)],
            )
            .await?;
        let mut bad: IndexMap<i32, Vec<i64>> = IndexMap::new();
        for (item, category, item_kind, category_kind) in rows {
            if !media_category_rules::can_also_belong(item_kind, category_kind) {
                bad.entry(category).or_default().push(item);
            }
        }
        for (category, items) in bad {
            removed += db
                .query::<MediaItemCategory>()
                .filter("`CategoryId` = ? AND `MediaItemId` IN ?", params![category, list(items)])
                .delete()
                .await? as i32;
        }
    }
    Ok(removed)
}

/// Meme regle sur une fiche pas encore enregistree : ses categories secondaires que `kind` n'admet pas.
pub(crate) async fn incompatible(db: &mut RadioDbContext, kind: ItemKind, secondary: &[MediaItemCategory]) -> DbResult<Vec<i32>> {
    if secondary.is_empty() {
        return Ok(Vec::new());
    }
    let kinds = db
        .query::<Category>()
        .filter("`Id` IN ?", params![list(secondary.iter().map(|s| s.category_id))])
        .columns::<(i32, ItemKind)>("`Id`, `Kind`")
        .await?;
    Ok(kinds
        .into_iter()
        .filter(|&(_, category)| !media_category_rules::can_also_belong(kind, category))
        .map(|(id, _)| id)
        .collect())
}

/// Ceux de ces identifiants qui appartiennent a la station.
async fn station_items(db: &mut RadioDbContext, station_id: i32, ids: &[i64]) -> DbResult<Vec<i64>> {
    let mut result = Vec::with_capacity(ids.len());
    for chunk in distinct(ids).chunks(MOVE_CHUNK) {
        let found = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
            .columns::<i64>("`Id`")
            .await?;
        result.extend(found);
    }
    Ok(result)
}

async fn folder_members(db: &mut RadioDbContext, folder_id: i32, items: &[i64]) -> DbResult<Vec<i64>> {
    db.query::<VirtualFolderItem>()
        .filter("`VirtualFolderId` = ? AND `MediaItemId` IN ?", params![folder_id, list(items)])
        .columns("`MediaItemId`")
        .await
}

/// Entree dans un dossier : ceux qui n'y sont pas deja (appartenance unique par dossier), a la suite. Rend ceux qui sont entres.
async fn add_to_folder(db: &mut RadioDbContext, folder_id: i32, ids: &[i64], now: DateTime) -> DbResult<Vec<i64>> {
    let mut present = HashSet::new();
    for chunk in ids.chunks(MOVE_CHUNK) {
        present.extend(folder_members(db, folder_id, chunk).await?);
    }
    let added: Vec<i64> = ids.iter().copied().filter(|id| !present.contains(id)).collect();
    if added.is_empty() {
        return Ok(added);
    }
    let last = db
        .query::<VirtualFolderItem>()
        .filter("`VirtualFolderId` = ?", params![folder_id])
        .column::<Option<i32>>("MAX(`SortOrder`)")
        .await?
        .flatten()
        .unwrap_or(0);
    let mut rows: Vec<VirtualFolderItem> = added
        .iter()
        .zip(last + 1..)
        .map(|(&media_item_id, sort_order)| VirtualFolderItem {
            virtual_folder_id: folder_id,
            media_item_id,
            added_at: now,
            sort_order,
        })
        .collect();
    db.add_range(&mut rows).await?;
    Ok(added)
}

/// Sortie d'un dossier ; l'element reste en mediatheque. Rend ceux qui y etaient.
async fn remove_from_folder(db: &mut RadioDbContext, folder_id: i32, ids: &[i64]) -> DbResult<Vec<i64>> {
    let mut removed = Vec::new();
    for chunk in ids.chunks(MOVE_CHUNK) {
        removed.extend(folder_members(db, folder_id, chunk).await?);
        db.query::<VirtualFolderItem>()
            .filter("`VirtualFolderId` = ? AND `MediaItemId` IN ?", params![folder_id, list(chunk)])
            .delete()
            .await?;
    }
    Ok(removed)
}

async fn apply_move(
    db: &mut RadioDbContext,
    station_id: i32,
    items: &[MoveItem],
    ignored: i32,
    to: &Destination,
) -> Result<MediaMoveResultDto> {
    Ok(transaction!(db, {
        let now = DateTime::utc_now();
        let mut moved = HashSet::new();
        let mut undo = MediaMoveUndoDto {
            folder_id: to.folder.as_ref().map(|f| f.id),
            from_folder_id: to.from_folder.as_ref().map(|f| f.id),
            ..Default::default()
        };
        let mut kind_changed = 0;
        let mut secondary_removed = 0;
        if let Some(category) = &to.category {
            let changing: Vec<&MoveItem> = items.iter().filter(|i| i.category_id != Some(category.id)).collect();
            let mut before: IndexMap<(Option<i32>, i32), MediaMoveUndoGroupDto> = IndexMap::new();
            let mut kinds: IndexMap<i32, Vec<i64>> = IndexMap::new();
            for item in &changing {
                let group = before
                    .entry((item.category_id, item.kind.value()))
                    .or_insert_with(|| MediaMoveUndoGroupDto {
                        category_id: item.category_id,
                        kind: item.kind,
                        ids: Vec::new(),
                    });
                group.ids.push(item.id);
                let after = media_move_rules::kind_after_move(item.kind, category.kind);
                if after != item.kind {
                    kinds.entry(after.value()).or_default().push(item.id);
                }
            }
            undo.categories = before.into_values().collect();
            let ids: Vec<i64> = changing.iter().map(|i| i.id).collect();
            for chunk in ids.chunks(MOVE_CHUNK) {
                db.query::<MediaItem>()
                    .filter("`Id` IN ?", params![list(chunk)])
                    .update("`CategoryId` = ?, `UpdatedAt` = ?", params![category.id, now])
                    .await?;
            }
            for (&kind, changed) in &kinds {
                kind_changed += changed.len() as i32;
                for chunk in changed.chunks(MOVE_CHUNK) {
                    db.query::<MediaItem>()
                        .filter("`Id` IN ?", params![list(chunk)])
                        .update("`Kind` = ?", params![kind])
                        .await?;
                }
            }
            // Nature changee par le deplacement (un titre range dans les jingles devient jingle) : ses categories secondaires d'une autre nature partent, sinon
            // une categorie de musique pourrait encore le tirer.
            secondary_removed = drop_incompatible_secondary(db, &kinds.into_values().flatten().collect::<Vec<_>>()).await?;
            // Categorie secondaire devenue principale : la ligne secondaire part, l'annulation la rendra (`was_secondary`).
            let mut was_secondary = Vec::new();
            for chunk in ids.chunks(MOVE_CHUNK) {
                let promoted = secondary_members(db, category.id, chunk).await?;
                db.query::<MediaItemCategory>()
                    .filter("`CategoryId` = ? AND `MediaItemId` IN ?", params![category.id, list(&promoted)])
                    .delete()
                    .await?;
                was_secondary.extend(promoted);
            }
            if !was_secondary.is_empty() {
                undo.secondary_category_id = Some(category.id);
                undo.was_secondary = Some(was_secondary);
            }
            moved.extend(ids);
        }

        let found: Vec<i64> = items.iter().map(|i| i.id).collect();
        if let Some(folder) = &to.folder {
            undo.folder_added = add_to_folder(db, folder.id, &found, now).await?;
        }
        if let Some(folder) = &to.from_folder {
            undo.folder_removed = remove_from_folder(db, folder.id, &found).await?;
        }
        moved.extend(undo.folder_added.iter().chain(&undo.folder_removed));
        if !moved.is_empty() {
            sync_versions::mark_changed(db, station_id, &[sync_domains::MEDIA]).await;
        }
        Ok::<_, DbError>(MediaMoveResultDto {
            applied: true,
            moved: moved.len() as i32,
            unchanged: (items.len() - moved.len()) as i32,
            ignored,
            kind_changed,
            undo: (!moved.is_empty()).then_some(undo),
            secondary_removed,
            ..Default::default()
        })
    })?)
}

async fn apply_undo(db: &mut RadioDbContext, station_id: i32, undo: &MediaMoveUndoDto) -> DbResult<MediaMoveResultDto> {
    transaction!(db, {
        let now = DateTime::utc_now();
        let mut touched = HashSet::new();
        let mut restored_kind = Vec::new();
        for group in &undo.categories {
            for chunk in distinct(&group.ids).chunks(MOVE_CHUNK) {
                db.query::<MediaItem>()
                    .filter("`StationId` = ? AND `Id` IN ?", params![station_id, list(chunk)])
                    .update(
                        "`CategoryId` = ?, `Kind` = ?, `UpdatedAt` = ?",
                        params![group.category_id, group.kind, now],
                    )
                    .await?;
                // La categorie principale remise ne reste pas aussi secondaire (un autre poste a pu l'y ajouter entre-temps : relecture).
                if let Some(primary) = group.category_id {
                    db.query::<MediaItemCategory>()
                        .filter("`CategoryId` = ? AND `MediaItemId` IN ?", params![primary, list(chunk)])
                        .delete()
                        .await?;
                }
                restored_kind.extend_from_slice(chunk);
                touched.extend(chunk);
            }
        }
        // Contrat 1.33 : la categorie de destination redevient secondaire pour ceux qui l'avaient avant le deplacement (s'ils ne l'ont pas reprise en
        // principale).
        if let (Some(category_id), Some(was)) = (undo.secondary_category_id, &undo.was_secondary) {
            for chunk in station_items(db, station_id, was).await?.chunks(MOVE_CHUNK) {
                let mut there: HashSet<i64> = secondary_members(db, category_id, chunk).await?.into_iter().collect();
                let primary = db
                    .query::<MediaItem>()
                    .filter("`Id` IN ? AND `CategoryId` = ?", params![list(chunk), category_id]);
                there.extend(primary.columns::<i64>("`Id`").await?);
                let mut rows: Vec<MediaItemCategory> = chunk
                    .iter()
                    .filter(|id| !there.contains(id))
                    .map(|&media_item_id| MediaItemCategory {
                        media_item_id,
                        category_id,
                        added_at: now,
                    })
                    .collect();
                db.add_range(&mut rows).await?;
                touched.extend(chunk);
            }
        }
        if let Some(folder_id) = undo.folder_id {
            let added = station_items(db, station_id, &undo.folder_added).await?;
            touched.extend(remove_from_folder(db, folder_id, &added).await?);
        }
        if let Some(folder_id) = undo.from_folder_id {
            let removed = station_items(db, station_id, &undo.folder_removed).await?;
            touched.extend(add_to_folder(db, folder_id, &removed, now).await?);
        }
        // La nature remise (un jingle redevenu musique) n'admet peut-etre plus une categorie secondaire posee entre-temps : meme regle que le deplacement.
        let secondary_removed = drop_incompatible_secondary(db, &restored_kind).await?;
        if !touched.is_empty() || secondary_removed > 0 {
            sync_versions::mark_changed(db, station_id, &[sync_domains::MEDIA]).await;
        }
        Ok::<_, DbError>(MediaMoveResultDto {
            applied: true,
            moved: touched.len() as i32,
            secondary_removed,
            ..Default::default()
        })
    })
}

/// Sources de tirage des horloges et des sequences de la station.
async fn sources_in_use(db: &mut RadioDbContext, station_id: i32) -> DbResult<Vec<SourceUse>> {
    let mut usage = Vec::new();
    let mut note = |category_id: Option<i32>, folder_id: Option<i32>, owner: String| {
        if category_id.is_some() || folder_id.is_some() {
            usage.push(SourceUse {
                category_id,
                folder_id,
                owner,
            });
        }
    };
    let clocks = db
        .query::<Clock>()
        .filter("`StationId` = ?", params![station_id])
        .order_by("`Id`")
        .include()
        .to_list()
        .await?;
    for clock in &clocks {
        // Sources des cas des creneaux Condition comprises (contrat 1.30) : une source videe laisserait le cas sans rien a tirer.
        let branches = clock.slots.iter().flat_map(|s| &s.branches).map(|b| &b.source);
        for source in clock.slots.iter().map(|s| &s.source).chain(branches) {
            note(source.category_id, source.virtual_folder_id, format!("l'horloge {}", clock.code));
        }
    }
    let sequences = db
        .query::<MusicTemplate>()
        .filter("`StationId` = ?", params![station_id])
        .order_by("`Id`")
        .include()
        .to_list()
        .await?;
    for sequence in &sequences {
        for source in sequence.slots.iter().map(|s| &s.source) {
            note(
                source.category_id,
                source.virtual_folder_id,
                format!("la séquence {}", sequence.code),
            );
        }
    }
    Ok(usage)
}

/// La question a poser avant d'ecrire, ou `None` pour un geste courant (changer un titre de categorie ne demande rien, meme quand une horloge tire dans les
/// deux). Deux raisons seulement : beaucoup d'elements ([`media_move_rules::CONFIRM_THRESHOLD`]) quand la rotation est touchee, ou une source d'horloge ou de
/// sequence qui n'aurait plus rien a tirer (les prochaines heures generees seraient en conflit).
async fn move_confirmation(
    db: &mut RadioDbContext,
    station_id: i32,
    items: &[MoveItem],
    to: &Destination,
) -> DbResult<Option<(String, String)>> {
    let usage = sources_in_use(db, station_id).await?;
    let mut problems = Vec::new();
    let mut users: Vec<&str> = Vec::new();
    let moving: Vec<&MoveItem> = match &to.category {
        Some(category) => items.iter().filter(|i| i.category_id != Some(category.id)).collect(),
        None => Vec::new(),
    };
    if let Some(category) = to.category.as_ref().filter(|_| !moving.is_empty()) {
        let categories = db
            .query::<Category>()
            .filter("`StationId` = ?", params![station_id])
            .columns::<(i32, Option<i32>, String)>("`Id`, `ParentId`, `Name`")
            .await?;
        let mut live = live_by_category(db, station_id).await?;
        // Les titres en categorie secondaire tirables aussi : un deplacement ne vide pas une source qui en garde.
        let secondary = db
            .rows::<(i32, i32)>(
                &format!("SELECT `s`.`CategoryId`, COUNT(*) {LIVE_SECONDARY} GROUP BY `s`.`CategoryId`"),
                &params![station_id],
            )
            .await?;
        for (id, count) in secondary {
            *live.entry(id).or_default() += count;
        }
        let mut after = live.clone();
        for item in moving.iter().filter(|i| i.is_live) {
            if let Some(was) = item.category_id {
                *after.entry(was).or_default() -= 1;
            }
            *after.entry(category.id).or_default() += 1;
        }
        let links: Vec<(i32, Option<i32>)> = categories.iter().map(|c| (c.0, c.1)).collect();
        let mut by_source: IndexMap<i32, Vec<&str>> = IndexMap::new();
        for source in &usage {
            if let Some(id) = source.category_id {
                by_source.entry(id).or_default().push(&source.owner);
            }
        }
        for (id, source_owners) in by_source {
            let subtree = MediaLibraryService::self_and_descendants(id, &links);
            let total = |counts: &HashMap<i32, i32>| subtree.iter().filter_map(|c| counts.get(c)).sum::<i32>();
            if total(&live) > 0 && total(&after) == 0 {
                let name = categories
                    .iter()
                    .find(|c| c.0 == id)
                    .map_or_else(|| format!("#{id}"), |c| c.2.clone());
                problems.push(format!("« {name} » n'aurait plus rien à tirer pour {}", owners(&source_owners)));
            }
        }
        let touched = |id: i32| id == category.id || moving.iter().any(|i| i.category_id == Some(id));
        users.extend(
            usage
                .iter()
                .filter(|u| u.category_id.is_some_and(touched))
                .map(|u| u.owner.as_str()),
        );
    }
    let users_of = |folder: &VirtualFolder| -> Vec<&str> {
        usage
            .iter()
            .filter(|u| u.folder_id == Some(folder.id))
            .map(|u| u.owner.as_str())
            .collect()
    };
    if let Some(from) = &to.from_folder {
        let sources = users_of(from);
        if !sources.is_empty() {
            let ids: HashSet<i64> = items.iter().map(|i| i.id).collect();
            let members = db
                .rows::<i64>(
                    "SELECT `v`.`MediaItemId` FROM `VirtualFolderItems` AS `v` JOIN `MediaItems` AS `m` ON `m`.`Id` = `v`.`MediaItemId` \
                     WHERE `v`.`VirtualFolderId` = ? AND `m`.`IsEnabled` AND NOT `m`.`IsMissing`",
                    &params![from.id],
                )
                .await?;
            if !members.is_empty() && members.iter().all(|m| ids.contains(m)) {
                problems.push(format!(
                    "le dossier « {} » n'aurait plus rien à tirer pour {}",
                    from.name,
                    owners(&sources)
                ));
            }
            users.extend(sources);
        }
    }
    if let Some(folder) = &to.folder {
        users.extend(users_of(folder));
    }

    let many = items.len() >= media_move_rules::CONFIRM_THRESHOLD as usize && (!moving.is_empty() || !users.is_empty());
    if !many && problems.is_empty() {
        return Ok(None);
    }
    let destination = match (&to.category, &to.folder, &to.from_folder) {
        (Some(category), _, _) => format!("vers « {} »", category.name),
        (_, Some(folder), _) => format!("vers le dossier « {} »", folder.name),
        (_, _, from) => format!("hors du dossier « {} »", from.as_ref().map_or("", |f| &f.name)),
    };
    let what = match items.len() {
        1 => "cet élément".to_owned(),
        n => format!("ces {n} éléments"),
    };
    let mut detail = Vec::new();
    if !problems.is_empty() {
        detail.push(format!(
            "{} : les prochaines heures générées y seraient en conflit.",
            problems.join(" ; ")
        ));
    } else if !users.is_empty() {
        detail.push(format!("Ces classements servent à {}.", owners(&users)));
    }
    detail.push(
        "Les fichiers ne bougent pas sur le disque ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas."
            .to_owned(),
    );
    Ok(Some((format!("Déplacer {what} {destination} ?"), detail.join(" "))))
}

/// « l'horloge MATIN », « l'horloge MATIN, la séquence STD et 2 autres ».
fn owners(owners: &[&str]) -> String {
    let mut names = owners.to_vec();
    names.sort_by(|a, b| text::cmp_ordinal(a, b));
    names.dedup();
    let head = names[..names.len().min(3)].join(", ");
    match names.len() {
        0..=3 => head,
        4 => format!("{head} et 1 autre"),
        n => format!("{head} et {} autres", n - 3),
    }
}

/// Texte sans espaces autour ; vide : absent.
fn clean(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}
