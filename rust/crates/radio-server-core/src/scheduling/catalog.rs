//! Porte de `Catalog.cs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use radio_automation::air_time;
use radio_contracts::{CuePointsDto, DateTime, DateTimeKind, ItemKind, text, week_masks};
use radio_server_data::{Category, MediaItem, PickSource, VirtualFolder, normalize_search_text};

use super::separation_index::SeparationIndex;

/// Element de mediatheque vu par le programmateur : champs utiles seulement (jamais la forme d'onde), cles normalisees pour les separations, derniere
/// reference connue (diffusion ou planification) pour l'ordre « le moins recemment diffuse d'abord ».
#[derive(Debug)]
pub struct Candidate {
    pub id: i64,
    pub kind: ItemKind,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub keys: CandidateKeys,
    pub file_path: String,
    pub duration_ms: i32,
    pub cues: CuePointsDto,
    pub air_length_ms: i32,
    pub fade_out_ms: i32,
    pub category_id: Option<i32>,
    pub folder_ids: Vec<i32>,
    /// Categories secondaires (complement ADR-0006 du 2026-11-17) : chacune peut tirer l'element, comme sa categorie principale. Les regles de
    /// categorie (fenetres, budget, plafond par heure) restent celles de `category_id` : elles suivent le titre, pas la source.
    pub secondary_category_ids: Vec<i32>,
    pub year: Option<i32>,
    pub energy: Option<i32>,
    pub genre: Option<String>,
    pub mood: Option<String>,
    pub start_date: Option<DateTime>,
    pub end_date: Option<DateTime>,
    pub daypart_hours_mask: i32,
    pub daypart_days_mask: i32,
    /// Masque 168 h (ADR-0028) ; prioritaire sur les masques heures × jours quand il existe.
    pub week_mask: Option<String>,
    pub is_missing: bool,
    last_ref: LastRef,
}

/// Cles d'un candidat dans l'historique des passages ([`SeparationIndex`]), faites une fois : element, titre, artiste, album (vides : pas de separation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CandidateKeys {
    pub item: String,
    pub title: String,
    pub artist: String,
    pub album: String,
}

impl CandidateKeys {
    pub fn new(id: i64, title_key: &str, artist_key: &str, album_key: &str) -> Self {
        CandidateKeys {
            item: SeparationIndex::item_key(id),
            title: SeparationIndex::title_key(title_key),
            artist: SeparationIndex::artist_key(artist_key),
            album: SeparationIndex::album_key(album_key),
        }
    }
}

/// Instant qui change alors que le candidat est partage (catalogue, lignes deja placees, sources de remplissage).
#[derive(Debug)]
struct LastRef(AtomicI64);

const JAMAIS: i64 = i64::MIN;

impl LastRef {
    fn new(at: Option<DateTime>) -> Self {
        LastRef(AtomicI64::new(at.map_or(JAMAIS, DateTime::ticks)))
    }
}

impl Default for Candidate {
    fn default() -> Self {
        Candidate {
            id: 0,
            kind: ItemKind::default(),
            title: String::new(),
            artist: String::new(),
            album: None,
            keys: CandidateKeys::default(),
            file_path: String::new(),
            duration_ms: 0,
            cues: CuePointsDto::default(),
            air_length_ms: 0,
            fade_out_ms: 3000,
            category_id: None,
            folder_ids: Vec::new(),
            secondary_category_ids: Vec::new(),
            year: None,
            energy: None,
            genre: None,
            mood: None,
            start_date: None,
            end_date: None,
            daypart_hours_mask: 0,
            daypart_days_mask: 0,
            week_mask: None,
            is_missing: false,
            last_ref: LastRef::new(None),
        }
    }
}

impl Candidate {
    pub fn from_media(m: &MediaItem, folder_ids: Vec<i32>, secondary_category_ids: Vec<i32>) -> Self {
        let cues = m.effective_cues();
        Candidate {
            id: m.id,
            kind: m.kind,
            title: m.title.clone(),
            artist: m.artist.clone(),
            album: m.album.clone(),
            keys: CandidateKeys::new(
                m.id,
                &keys::title(Some(&m.artist), Some(&m.title)),
                &keys::artist(Some(&m.artist)),
                &keys::album(Some(m.album_artist.as_deref().unwrap_or(&m.artist)), m.album.as_deref()),
            ),
            file_path: m.file_path.clone(),
            duration_ms: m.duration_ms,
            air_length_ms: air_time::line_ms(m.kind, Some(&m.file_path), &cues, m.duration_ms),
            fade_out_ms: cues.fade_out_ms.unwrap_or(3000),
            cues,
            category_id: m.category_id,
            folder_ids,
            secondary_category_ids,
            year: m.year,
            energy: m.energy,
            genre: m.genre.clone(),
            mood: m.mood.clone(),
            start_date: m.start_date,
            end_date: m.end_date,
            daypart_hours_mask: m.daypart_hours_mask,
            daypart_days_mask: m.daypart_days_mask,
            week_mask: m.week_mask.clone(),
            is_missing: m.is_missing,
            last_ref: LastRef::new(m.last_played_at),
        }
    }

    /// Derniere diffusion ou planification connue (UTC), mise a jour par le catalogue ([`MediaCatalog::touch`]).
    pub fn last_ref(&self) -> Option<DateTime> {
        Some(self.last_ref.0.load(Ordering::Relaxed))
            .filter(|t| *t != JAMAIS)
            .map(|t| DateTime::from_ticks(t, DateTimeKind::Utc))
    }

    pub fn with_last_ref(self, at: Option<DateTime>) -> Self {
        Candidate {
            last_ref: LastRef::new(at),
            ..self
        }
    }

    /// Dates de validite et dayparting, en heure locale de la station.
    pub fn is_available_at(&self, local: DateTime) -> bool {
        if self.start_date.is_some_and(|s| local.date() < s.date()) || self.end_date.is_some_and(|e| local.date() > e.date()) {
            return false;
        }
        let (day, hour) = (local.day_of_week(), local.hour());
        if let Some(week) = self.week_mask.as_deref().filter(|w| text::len(w) == week_masks::LENGTH as usize) {
            return week_masks::is_allowed(Some(week), day, hour as i32);
        }
        let on = |mask: i32, bit: u32| mask == 0 || mask & (1 << bit) != 0;
        on(self.daypart_hours_mask, hour) && on(self.daypart_days_mask, day as u32)
    }

    pub fn is_slow(&self, slow_energy_max: i32) -> bool {
        self.energy.is_some_and(|e| e <= slow_energy_max)
    }

    /// « Artiste - Titre », ou le titre seul pour l'habillage sans artiste.
    pub fn name(&self) -> String {
        display_name(&self.artist, &self.title)
    }

    /// Le plus ancien d'abord ; jamais reference passe devant.
    fn order_key(&self) -> i64 {
        match self.last_ref.0.load(Ordering::Relaxed) {
            JAMAIS => 0,
            ticks => ticks,
        }
    }
}

pub(crate) fn display_name(artist: &str, title: &str) -> String {
    if text::is_blank(Some(artist)) {
        title.to_owned()
    } else {
        format!("{artist} - {title}")
    }
}

impl fmt::Display for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} - {}", self.id, self.artist, self.title)
    }
}

/// Cles de separation normalisees (minuscules, sans accents).
pub mod keys {
    use super::*;

    pub fn artist(artist: Option<&str>) -> String {
        normalize_search_text(&[artist])
    }

    pub fn title(artist: Option<&str>, title: Option<&str>) -> String {
        format!("{}|{}", normalize_search_text(&[artist]), normalize_search_text(&[title]))
    }

    pub fn album(artist: Option<&str>, album: Option<&str>) -> String {
        if text::is_blank(album) {
            String::new()
        } else {
            format!("{}|{}", normalize_search_text(&[artist]), normalize_search_text(&[album]))
        }
    }

    /// Masque de dayparting a partir d'une liste d'heures (0..23).
    pub fn hours_mask(hours: &[u32]) -> i32 {
        hours.iter().fold(0, |m, h| m | (1 << h))
    }

    /// Masque de dayparting a partir d'une liste de jours (0 dimanche .. 6 samedi).
    pub fn days_mask(days: &[u32]) -> i32 {
        hours_mask(days)
    }
}

/// Rang d'un candidat dans l'ordre du tirage : derniere reference, puis numero ; le dernier champ est son indice dans le catalogue.
type Rank = (i64, i64, usize);

/// Les candidats d'une source deja demandee, tenus a jour a chaque reference : un tirage ne parcourt que son bassin, pas toute la mediatheque.
#[derive(Debug)]
struct Pool {
    source: PickSource,
    ordered: BTreeSet<Rank>,
    /// Taille annoncee ([`MediaCatalog::pool_size`]).
    size: Option<usize>,
}

/// Catalogue en memoire des candidats d'une station, trie par derniere reference croissante (jamais diffuse d'abord), avec resolution des
/// sous-categories et des sous-arbres de dossiers virtuels. Construit une fois par generation.
#[derive(Debug, Default)]
pub struct MediaCatalog {
    items: Vec<Arc<Candidate>>,
    by_id: HashMap<i64, usize>,
    category_tree: HashMap<i32, HashSet<i32>>,
    folder_tree: HashMap<i32, HashSet<i32>>,
    category_names: HashMap<i32, String>,
    folder_names: HashMap<i32, String>,
    pools: Vec<Pool>,
    sizes: HashMap<SizeKey, usize>,
}

/// La source en mots, sa categorie et son dossier.
type SizeKey = (String, Option<i32>, Option<i32>);

impl MediaCatalog {
    pub fn new(items: impl IntoIterator<Item = Arc<Candidate>>) -> Self {
        let mut catalog = Self::default();
        for c in items {
            if let std::collections::hash_map::Entry::Vacant(entry) = catalog.by_id.entry(c.id) {
                entry.insert(catalog.items.len());
                catalog.items.push(c);
            }
        }
        catalog
    }

    pub fn with_categories(mut self, categories: &[Category]) -> Self {
        for cat in categories {
            let name = if text::is_blank(Some(&cat.name)) { &cat.code } else { &cat.name };
            self.category_names.insert(cat.id, name.clone());
            // Un niveau de sous-categories (modele Category), on descend quand meme recursivement par securite.
            let mut set = HashSet::from([cat.id]);
            let mut stack = vec![cat.id];
            while let Some(id) = stack.pop() {
                for child in categories.iter().filter(|x| x.parent_id == Some(id)) {
                    if set.insert(child.id) {
                        stack.push(child.id);
                    }
                }
            }
            self.category_tree.insert(cat.id, set);
        }
        self
    }

    pub fn with_folders(mut self, folders: &[VirtualFolder]) -> Self {
        for f in folders {
            let prefix = format!("{}/", f.path.trim_end_matches('/'));
            self.folder_names.insert(f.id, f.path.clone());
            let tree = folders
                .iter()
                .filter(|x| x.id == f.id || x.path.starts_with(&prefix))
                .map(|x| x.id)
                .collect();
            self.folder_tree.insert(f.id, tree);
        }
        self
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn by_id(&self, id: i64) -> Option<&Arc<Candidate>> {
        self.by_id.get(&id).map(|i| &self.items[*i])
    }

    /// Tous les candidats, dans l'ordre ou ils ont ete donnes.
    pub fn items(&self) -> &[Arc<Candidate>] {
        &self.items
    }

    /// Nom de la categorie (nom, sinon code) quand le catalogue le connait.
    pub fn category_name(&self, id: i32) -> Option<&str> {
        self.category_names.get(&id).map(String::as_str)
    }

    /// Source dite a un operateur : « la catégorie MUSIQUE », « le dossier /Musique/80s », « toute la médiathèque », avec ses filtres (« années
    /// 1980-1989 », « énergie 6-10 », genre, humeur). Jamais un identifiant nu quand le nom est connu.
    pub fn describe(&self, src: &PickSource) -> String {
        let mut parts = Vec::new();
        if let Some(c) = src.category_id {
            parts.push(match self.category_names.get(&c) {
                Some(name) => format!("la catégorie {name}"),
                None => format!("la catégorie n° {c}"),
            });
        }
        if let Some(f) = src.virtual_folder_id {
            parts.push(match self.folder_names.get(&f) {
                Some(path) => format!("le dossier {path}"),
                None => format!("le dossier n° {f}"),
            });
        }
        let head = if parts.is_empty() {
            "toute la médiathèque".to_owned()
        } else {
            parts.join(" et ")
        };
        let mut filters = Vec::new();
        match (src.year_from, src.year_to) {
            (Some(from), Some(to)) => filters.push(format!("années {from}-{to}")),
            (Some(from), None) => filters.push(format!("à partir de {from}")),
            (None, Some(to)) => filters.push(format!("jusqu'en {to}")),
            (None, None) => {}
        }
        if src.energy_min.is_some() || src.energy_max.is_some() {
            let bound = |v: Option<i32>| v.map_or_else(|| "…".to_owned(), |v| v.to_string());
            filters.push(format!("énergie {}-{}", bound(src.energy_min), bound(src.energy_max)));
        }
        if let Some(genre) = src.genre.as_deref().filter(|g| !g.is_empty()) {
            filters.push(format!("genre {genre}"));
        }
        if let Some(mood) = src.mood.as_deref().filter(|m| !m.is_empty()) {
            filters.push(format!("humeur {mood}"));
        }
        if filters.is_empty() {
            head
        } else {
            format!("{head} ({})", filters.join(", "))
        }
    }

    /// Filtres durs de la source (categorie avec sous-categories, dossier avec sous-arbre, annee, energie, genre, humeur).
    pub fn matches(&self, c: &Candidate, src: &PickSource) -> bool {
        let within =
            |tree: &HashMap<i32, HashSet<i32>>, wanted: i32, id: i32| tree.get(&wanted).map_or(id == wanted, |set| set.contains(&id));
        if let Some(cat) = src.category_id
            && !c
                .category_id
                .iter()
                .chain(&c.secondary_category_ids)
                .any(|id| within(&self.category_tree, cat, *id))
        {
            return false;
        }
        if let Some(folder) = src.virtual_folder_id
            && !c.folder_ids.iter().any(|id| within(&self.folder_tree, folder, *id))
        {
            return false;
        }
        let between = |value: Option<i32>, min: Option<i32>, max: Option<i32>| {
            min.is_none_or(|m| value.is_some_and(|v| v >= m)) && max.is_none_or(|m| value.is_some_and(|v| v <= m))
        };
        let same = |value: &Option<String>, wanted: &Option<String>| match wanted.as_deref() {
            None | Some("") => true,
            Some(wanted) => value.as_deref().is_some_and(|v| text::eq_ignore_case(v, wanted)),
        };
        between(c.year, src.year_from, src.year_to)
            && between(c.energy, src.energy_min, src.energy_max)
            && same(&c.genre, &src.genre)
            && same(&c.mood, &src.mood)
    }

    /// Indice du bassin de la source dans le cache, fait a la premiere demande.
    fn pool(&mut self, src: &PickSource) -> usize {
        self.pools.iter().position(|p| p.source == *src).unwrap_or_else(|| {
            let ordered = (0..self.items.len())
                .filter(|i| self.matches(&self.items[*i], src))
                .map(|i| rank(&self.items[i], i))
                .collect();
            self.pools.push(Pool {
                source: src.clone(),
                ordered,
                size: None,
            });
            self.pools.len() - 1
        })
    }

    /// Candidats de la source, du moins recemment reference au plus recent.
    pub fn matching(&mut self, src: &PickSource) -> impl Iterator<Item = &Arc<Candidate>> {
        let pool = self.pool(src);
        self.pools[pool].ordered.iter().map(|(_, _, i)| &self.items[*i])
    }

    /// Taille du bassin d'une source (filtres durs seulement, sans dayparts ni regles).
    ///
    /// Comme le C#, deux sources qui s'ecrivent pareil partagent la taille de la premiere demandee : le genre « Pop » et l'humeur « Pop ». La fenetre aleatoire du
    /// tirage en depend, donc les titres programmes : garde tel quel.
    pub fn pool_size(&mut self, src: &PickSource) -> usize {
        let index = self.pool(src);
        let pool = &mut self.pools[index];
        *pool.size.get_or_insert_with(|| {
            let key = (src.to_string(), src.category_id, src.virtual_folder_id);
            *self.sizes.entry(key).or_insert(pool.ordered.len())
        })
    }

    /// Enregistre une reference (diffusion ou planification) : l'element recule dans l'ordre de tirage.
    pub fn touch(&mut self, c: &Candidate, at_utc: DateTime) {
        if c.last_ref().is_some_and(|last| last >= at_utc) {
            return;
        }
        let index = self.by_id.get(&c.id).copied();
        let before = index.map(|i| rank(c, i));
        c.last_ref.0.store(at_utc.ticks(), Ordering::Relaxed);
        if let (Some(before), Some(i)) = (before, index) {
            for pool in &mut self.pools {
                if pool.ordered.remove(&before) {
                    pool.ordered.insert(rank(c, i));
                }
            }
        }
    }
}

fn rank(c: &Candidate, index: usize) -> Rank {
    (c.order_key(), c.id, index)
}
