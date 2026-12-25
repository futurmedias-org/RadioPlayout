//! Mediatheque de demonstration en memoire (sans serveur). Porte de `DemoMediaStore.cs`.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use indexmap::{IndexMap, IndexSet};
use radio_audio::{AudioDecoderFactory, AudioFormat};
use radio_client_core::api::api_media_store::CATEGORY_DELETE_TOO_OLD;
use radio_client_core::media_store::MediaStore;
use radio_client_core::{Error, Progress, Result, wav_peak_reader};
use radio_contracts::{
    CategoryCreateRequest, CategoryDto, CuePointsDto, DateTime, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto,
    MediaCategoryRefusalDto, MediaDeleteRefusalDto, MediaDeleteRequest, MediaDeleteResultDto, MediaDeletedDto, MediaDetailDto,
    MediaFileOutcome, MediaHistoryDto, MediaHistoryEntryDto, MediaItemDto, MediaMoveRequest, MediaMoveResultDto, MediaMoveUndoDto,
    MediaMoveUndoGroupDto, MediaPageDto, MediaQueryDto, MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest, MediaUploadRequest,
    MediaUploadResultDto, VirtualFolderDto, VirtualFolderMoveResultDto, media_category_rules, media_delete_rules, media_move_rules, text,
    virtual_folder_move_rules, week_masks,
};

use super::category_rules;
use super::demo_log_store::Clock;
use crate::dotnet_random::DotnetRandom;
use crate::support::{blocking, count, days, hours, lock, owned, report};
use crate::text_order::TextKey;

/// Duree (ms) d'un fichier ajoute, lue par le decodeur du poste ; `None` : illisible.
pub type DurationReader = Arc<dyn Fn(&str) -> Option<i32> + Send + Sync>;

/// Ce que la demonstration joue. Par defaut, un serveur a jour ; les tests jouent un serveur plus ancien ou des refus.
#[derive(Debug, Clone)]
pub struct DemoMediaOptions {
    /// Pause entre deux paliers de progression de l'envoi simule (0 dans les tests).
    pub upload_step_delay: Duration,
    /// Suppression definitive, comme un serveur 1.24 ; faux : l'ancienne corbeille seulement.
    pub deletes_for_good: bool,
    /// Elements refuses a la suppression, avec la raison.
    pub delete_refusals: HashMap<i64, String>,
    /// Deplace les dossiers, comme un serveur 1.36.
    pub knows_folder_move: bool,
    /// Categories secondaires, comme un serveur 1.33.
    pub knows_secondary_categories: bool,
    /// Supprime les categories, comme un serveur 1.25 ; faux : sans raisons de refus dans la liste.
    pub deletes_categories: bool,
    /// Raisons de plus, par categorie, de refuser la suppression : la demonstration n'a ni horloges, ni sequences, ni racines de scan a elle.
    pub category_refusals: HashMap<i32, String>,
}

impl Default for DemoMediaOptions {
    fn default() -> Self {
        DemoMediaOptions {
            upload_step_delay: Duration::from_millis(120),
            deletes_for_good: true,
            delete_refusals: HashMap::new(),
            knows_folder_move: true,
            knows_secondary_categories: true,
            deletes_categories: true,
            category_refusals: HashMap::new(),
        }
    }
}

/// Categories, dossiers, une soixantaine d'elements avec dates de passage, historique synthetique, fiches retouchees le temps de la session. Les fichiers de demonstration sont
/// repartis sur les elements pour que la pre-ecoute fonctionne. Ajout de fichiers simule (ADR-0035). Memes regles et memes refus que le serveur, sauf les horloges, sequences et
/// racines de scan qu'elle n'a pas.
pub struct DemoMediaStore {
    duration_reader: Option<DurationReader>,
    state: Mutex<State>,
}

struct State {
    clock: Clock,
    options: DemoMediaOptions,
    next_id: i64,
    categories: Vec<CategoryDto>,
    folders: Vec<VirtualFolderDto>,
    next_folder_id: i32,
    items: IndexMap<i64, MediaDetailDto>,
    /// (dossier, element) : un element peut etre dans plusieurs dossiers.
    members: HashSet<(i32, i64)>,
    delete_calls: i32,
    move_calls: i32,
    secondary_calls: i32,
    category_delete_calls: i32,
}

impl Default for DemoMediaStore {
    fn default() -> Self {
        Self::new(&[], None)
    }
}

impl fmt::Debug for DemoMediaStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("DemoMediaStore")
            .field("options", &state.options)
            .field("items", &state.items.len())
            .field("categories", &state.categories.len())
            .field("folders", &state.folders.len())
            .finish_non_exhaustive()
    }
}

/// (artiste, titre, secondes, categorie, annee)
const MUSIC: &[(&str, &str, i32, i32, i32)] = &[
    ("Dua Lipa", "Houdini", 185, 1, 2023),
    ("The Weeknd", "Blinding Lights", 200, 2, 2019),
    ("Angèle", "Bruxelles je t'aime", 194, 3, 2021),
    ("Stromae", "Alors on danse", 207, 3, 2009),
    ("Harry Styles", "As It Was", 167, 2, 2022),
    ("Aya Nakamura", "Djadja", 170, 3, 2018),
    ("Clara Luciani", "Respire encore", 213, 1, 2021),
    ("Zaho de Sagazan", "La symphonie des éclairs", 231, 1, 2023),
    ("Daft Punk", "Get Lucky", 248, 3, 2013),
    ("Eddy de Pretto", "Kid", 185, 2, 2018),
    ("Vianney", "D'or et d'étain", 188, 1, 2024),
    ("Tove Lo", "Des fleurs (feat. Stromae)", 166, 1, 2024),
    ("Olivia Dean", "Man I Need", 182, 1, 2025),
    ("Mosimann", "Soon (feat. Gaëtan Roussel)", 147, 1, 2025),
    ("Martin Garrix", "Repeat It (feat. Ed Sheeran)", 188, 4, 2025),
    ("Jérémy Frérot", "Frérot", 160, 1, 2025),
    ("DJ Goja", "Mi Chico", 124, 4, 2025),
    ("Adèle Castillon", "Été avec toi", 185, 1, 2025),
    ("Nade", "Toucher du doigt", 180, 2, 2024),
    ("Dominic Fike", "Babydoll", 97, 2, 2018),
    ("BTS", "SWIM", 154, 2, 2025),
    ("Simia", "Dehors", 181, 1, 2025),
    ("Oliver Malcolm", "Ghosts", 204, 2, 2023),
    ("Teddy Swims", "Mr. Know It All", 195, 1, 2025),
    ("Petit Biscuit", "soft bleeding", 173, 4, 2024),
    ("Luiza", "La Vida Loca", 183, 1, 2025),
    ("Fredz", "Si on revenait en arrière", 133, 1, 2025),
    ("Pierre de Maere", "Je pense à vous", 171, 2, 2024),
    ("Yodelice", "What's The Cure?", 164, 1, 2025),
    ("Jessie Reyez", "N.Y.F.F.", 134, 2, 2025),
    ("Demi Lovato", "Low Rise Jeans", 204, 1, 2025),
    ("Nerlov", "Merci", 216, 3, 2020),
    ("Cecilia Pascal", "Villain", 152, 1, 2025),
    ("Indochine", "L'aventurier", 220, 3, 1982),
    ("Téléphone", "Un autre monde", 262, 3, 1984),
    ("Mylène Farmer", "Désenchantée", 315, 3, 1991),
];

/// (titre, secondes, categorie, nature)
const IMAGING: &[(&str, i32, i32, ItemKind)] = &[
    ("Jingle top horaire", 8, 5, ItemKind::Id),
    ("Jingle court", 4, 5, ItemKind::Id),
    ("Slogan C — Star Lighter", 8, 5, ItemKind::Id),
    ("Rapid ID — Creators Hero", 4, 5, ItemKind::Id),
    ("Le son de votre été", 6, 6, ItemKind::Sweeper),
    ("Sweeper court K", 4, 6, ItemKind::Sweeper),
    ("Sweeper slogan K", 3, 6, ItemKind::Sweeper),
    ("Tunnel pub 09:15 — 4 spots", 118, 7, ItemKind::Ad),
    ("Spot Garage du centre", 30, 7, ItemKind::Ad),
    ("Spot Festival de l'été", 25, 7, ItemKind::Ad),
    ("Flash info national", 180, 8, ItemKind::News),
    ("Tapis météo 60 s", 60, 9, ItemKind::Bed),
    ("Tapis info 90 s", 90, 9, ItemKind::Bed),
    ("Ambiance plage", 30, 11, ItemKind::Jingle),
    ("Ambiance stade", 25, 13, ItemKind::Jingle),
    ("Applaudissements", 8, 13, ItemKind::Jingle),
    ("Impact grave", 3, 12, ItemKind::Jingle),
    ("Whoosh rapide", 2, 12, ItemKind::Jingle),
];

fn categories() -> Vec<CategoryDto> {
    use ItemKind as K;
    // Dossiers imbriques (« Bruitages » et ses sous-dossiers) : chevrons de l'arbre ; « Émissions spéciales » est vide (masquee par defaut).
    [
        (1, "CURRENT", "Nouveautés", K::Music, "#3B82F6", None),
        (2, "RECURRENT", "Récurrents", K::Music, "#2563EB", None),
        (3, "GOLD", "Gold", K::Music, "#D97706", None),
        (4, "CLUB", "Club", K::Music, "#7C3AED", Some(3)),
        (5, "ID", "Identifiants", K::Id, "#10B981", None),
        (6, "SWEEPER", "Sweepers", K::Sweeper, "#059669", None),
        (7, "PUB", "Publicité", K::Ad, "#EF4444", None),
        (8, "NEWS", "Info", K::News, "#F59E0B", None),
        (9, "BED", "Tapis", K::Bed, "#6B7280", None),
        (10, "BRUITAGES", "Bruitages", K::Jingle, "#64748B", None),
        (11, "AMBIANCES", "Ambiances", K::Jingle, "#64748B", Some(10)),
        (12, "IMPACTS", "Impacts", K::Jingle, "#64748B", Some(10)),
        (13, "FOULE", "Foule", K::Jingle, "#64748B", Some(11)),
        (14, "EMISSIONS", "Émissions spéciales", K::Music, "#0EA5E9", None),
    ]
    .map(|(id, code, name, kind, color, parent_id)| CategoryDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: name.to_owned(),
        kind,
        color: owned(color),
        parent_id,
        delete_blockers: None,
    })
    .into()
}

fn root_folder(id: i32, name: &str) -> VirtualFolderDto {
    VirtualFolderDto {
        id,
        station_id: 1,
        parent_id: None,
        name: name.to_owned(),
        path: format!("/{name}"),
    }
}

impl DemoMediaStore {
    /// `demo_files` : fichiers lisibles repartis sur les elements (vide : des chemins de serveur). Sans `duration_reader`, seul un WAV donne sa duree, les autres sont estimes.
    pub fn new(demo_files: &[String], duration_reader: Option<DurationReader>) -> Self {
        Self::with_clock(demo_files, duration_reader, Arc::new(DateTime::utc_now))
    }

    /// Comme `new`, a l'heure de `clock` (session de demonstration ouverte a un instant choisi).
    pub fn with_clock(demo_files: &[String], duration_reader: Option<DurationReader>, clock: Clock) -> Self {
        let mut state = State {
            clock,
            options: DemoMediaOptions::default(),
            next_id: 1,
            categories: categories(),
            folders: vec![root_folder(1, "Sélection semaine"), root_folder(2, "Été 2026")],
            next_folder_id: 3,
            items: IndexMap::new(),
            members: HashSet::new(),
            delete_calls: 0,
            move_calls: 0,
            secondary_calls: 0,
            category_delete_calls: 0,
        };
        state.seed(demo_files);
        DemoMediaStore {
            duration_reader,
            state: Mutex::new(state),
        }
    }

    pub fn options(&self) -> DemoMediaOptions {
        lock(&self.state).options.clone()
    }

    /// Change ce que la demonstration joue.
    pub fn configure(&self, change: impl FnOnce(&mut DemoMediaOptions)) {
        change(&mut lock(&self.state).options);
    }

    /// Appels a `delete`, apercus compris.
    pub fn delete_calls(&self) -> i32 {
        lock(&self.state).delete_calls
    }

    /// Appels a `move_media` (un geste = un appel, confirmation mise a part).
    pub fn move_calls(&self) -> i32 {
        lock(&self.state).move_calls
    }

    /// Appels a `set_secondary_category` (un geste = un appel par categorie).
    pub fn secondary_calls(&self) -> i32 {
        lock(&self.state).secondary_calls
    }

    pub fn category_delete_calls(&self) -> i32 {
        lock(&self.state).category_delete_calls
    }

    /// Dossiers virtuels, dans l'ordre de creation : un dossier deplace peut venir avant son nouveau parent.
    pub fn folders(&self) -> Vec<VirtualFolderDto> {
        lock(&self.state).folders.clone()
    }

    /// Longue liste de categories (captures, tests) : chacune recoit `items` elements neutres de sa nature.
    pub fn add_category(&self, category: CategoryDto, items: usize) {
        let mut state = lock(&self.state);
        for i in 1..=items {
            let id = state.new_id();
            let now = (state.clock)();
            let item = MediaDetailDto {
                title: format!("{} {i}", category.name),
                artist: "Radio Démo".to_owned(),
                file_path: format!("/srv/audio/demo/{id}.mp3"),
                file_size: 800_000,
                sample_rate: Some(48_000),
                codec: owned("mp3"),
                loudness_lufs: Some(-16.0),
                loudness_range_lu: Some(3.0),
                true_peak_dbtp: Some(-1.0),
                replay_gain_db: Some(0.0),
                analyzed_at: Some(now - days(60)),
                cues: CuePointsDto {
                    cue_out_ms: Some(30_000),
                    segue_ms: Some(29_000),
                    fade_out_ms: Some(200),
                    ..Default::default()
                },
                added_at: now - days(200),
                updated_at: now,
                ..item_in(id, &category, 30_000)
            };
            state.items.insert(id, item);
        }
        state.categories.push(category);
    }
}

/// Fiche en service de cette categorie, le reste a remplir.
fn item_in(id: i64, category: &CategoryDto, duration_ms: i32) -> MediaDetailDto {
    MediaDetailDto {
        id,
        station_id: 1,
        kind: category.kind,
        category_id: Some(category.id),
        category_name: Some(category.name.clone()),
        is_enabled: true,
        duration_ms,
        channels: Some(2),
        ..Default::default()
    }
}

/// « Artiste - Titre.mp3 » → (Artiste, Titre) ; sinon le nom sans extension devient le titre.
pub fn guess_tags(file_name: &str) -> (String, String) {
    let name = base_name(file_name);
    let stem = name.rfind('.').map_or(name, |dot| &name[..dot]).replace('_', " ");
    let stem = stem.trim();
    match stem.split_once(" - ") {
        Some((artist, title)) if !artist.is_empty() => (artist.trim().to_owned(), title.trim().to_owned()),
        _ => (String::new(), stem.to_owned()),
    }
}

/// Sans lecture possible : 128 kbit/s supposes, borne entre 5 s et 10 min.
pub fn estimate_duration_ms(length: i64) -> i32 {
    (length.saturating_mul(8) / 128).clamp(5_000, 600_000) as i32
}

/// Lecteur de duree adosse a une fabrique de decodeurs du moteur.
pub fn duration_reader(factory: Arc<dyn AudioDecoderFactory>) -> DurationReader {
    Arc::new(move |path| {
        if !factory.supports(path) {
            return None;
        }
        let duration = factory.open(path, AudioFormat::CD).ok()?.total_duration()?;
        (duration.ticks() > 0).then(|| duration.total_milliseconds() as i32)
    })
}

/// Sans decodeur fourni : la duree d'un WAV se lit dans son en-tete.
fn wav_duration_ms(path: &str) -> Option<i32> {
    if !extension(path).eq_ignore_ascii_case("wav") {
        return None;
    }
    Some(wav_peak_reader::try_read(Path::new(path), wav_peak_reader::MS_PER_COLUMN)?.duration_ms)
}

/// `Path.GetFileName`, avec les separateurs du poste.
fn base_name(path: &str) -> &str {
    path.rsplit(|c: char| c == '/' || (cfg!(windows) && matches!(c, '\\' | ':')))
        .next()
        .unwrap_or(path)
}

/// Extension sans son point.
fn extension(path: &str) -> &str {
    let name = base_name(path);
    name.rfind('.').map_or("", |dot| &name[dot + 1..])
}

fn secondary(d: &MediaDetailDto) -> &[i32] {
    d.secondary_category_ids.as_deref().unwrap_or_default()
}

fn label(d: &MediaDetailDto) -> String {
    media_delete_rules::label(Some(&d.artist), Some(&d.title))
}

fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Music => "Musique",
        ItemKind::Id => "Identifiants",
        ItemKind::Sweeper => "Sweepers",
        ItemKind::Ad => "Publicité",
        ItemKind::News => "Info",
        ItemKind::Bed => "Tapis",
        ItemKind::Jingle => "Jingles",
        ItemKind::Voicetrack => "Voice tracks",
        _ => "Autres",
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::InvalidArgument(message.into()))
}

fn conflict<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::InvalidOperation(message.into()))
}

fn too_old<T>(message: &str) -> Result<T> {
    Err(Error::NotSupported(message.to_owned()))
}

fn distinct(ids: &[i64]) -> Vec<i64> {
    ids.iter().copied().collect::<IndexSet<_>>().into_iter().collect()
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortKey {
    Number(i64),
    Text(TextKey),
}

fn sort_key(d: &MediaDetailDto, order_by: &str) -> SortKey {
    let text = |t: String| SortKey::Text(TextKey::new(&t));
    match order_by {
        "title" => text(d.title.clone()),
        "year" => SortKey::Number(d.year.unwrap_or(0).into()),
        "added" => SortKey::Number(d.added_at.ticks()),
        "lastplayed" => SortKey::Number(d.last_played_at.map_or(0, DateTime::ticks)),
        "duration" => SortKey::Number(d.duration_ms.into()),
        "album" => text(format!("{}{}{}", d.album.as_deref().unwrap_or_default(), d.artist, d.title)),
        "kind" => text(format!("{:02}{}{}", d.kind.value(), d.artist, d.title)),
        _ => text(format!("{}\u{1}{}", d.artist, d.title)),
    }
}

fn to_item(d: &MediaDetailDto) -> MediaItemDto {
    MediaItemDto {
        id: d.id,
        station_id: d.station_id,
        kind: d.kind,
        category_id: d.category_id,
        title: d.title.clone(),
        artist: d.artist.clone(),
        album: d.album.clone(),
        year: d.year,
        duration_ms: d.duration_ms,
        cues: d.cues.clone(),
        loudness_lufs: d.loudness_lufs,
        file_path: d.file_path.clone(),
        is_missing: d.is_missing,
        added_at: d.added_at,
        last_played_at: d.last_played_at,
        play_count: d.play_count,
        start_date: d.start_date,
        end_date: d.end_date,
        secondary_category_ids: Some(secondary(d).to_vec()),
    }
}

impl State {
    fn new_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn category(&self, id: i32) -> Option<&CategoryDto> {
        self.categories.iter().find(|c| c.id == id)
    }

    fn folder(&self, id: i32) -> Option<&VirtualFolderDto> {
        self.folders.iter().find(|f| f.id == id)
    }

    fn seed(&mut self, demo_files: &[String]) {
        let mut rng = DotnetRandom::new(11);
        let now = (self.clock)();
        let file = |id: i64| match demo_files.len() {
            0 => format!("/srv/audio/demo/{id}.mp3"),
            n => demo_files[(id % n as i64) as usize].clone(),
        };
        for &(artist, title, seconds, category, year) in MUSIC {
            let id = self.new_id();
            let duration = seconds * 1000;
            let Some(category) = self.category(category) else { continue };
            // Les tirages se suivent dans cet ordre.
            let intro = 8_000 + rng.next_range(0, 20_000);
            let bpm = 100 + rng.next_max(40);
            let energy = rng.next_range(3, 10);
            let size = 5_000_000 + rng.next_max(3_000_000);
            let loudness = -12.5 + rng.next_double() * 4.0;
            let range = 6.0 + rng.next_double() * 4.0;
            let replay_gain = -3.2 + rng.next_double() * 2.0;
            let added = days(rng.next_range(10, 400).into());
            let updated = days(rng.next_range(0, 10).into());
            let played = hours(rng.next_range(1, 300).into());
            let play_count = rng.next_range(0, 80);
            let item = MediaDetailDto {
                title: title.to_owned(),
                artist: artist.to_owned(),
                year: Some(year),
                genre: owned("Pop"),
                language: owned("fr"),
                bpm: Some(bpm),
                energy: Some(energy),
                is_missing: id == 11,
                file_path: file(id),
                file_size: size.into(),
                sample_rate: Some(44_100),
                bitrate_kbps: Some(320),
                codec: owned("mp3"),
                loudness_lufs: Some(loudness),
                loudness_range_lu: Some(range),
                true_peak_dbtp: Some(-0.8),
                replay_gain_db: Some(replay_gain),
                analyzed_at: Some(now - days(30)),
                cues: CuePointsDto {
                    cue_out_ms: Some(duration),
                    intro_end_ms: Some(intro),
                    outro_start_ms: Some(duration - 15_000),
                    segue_ms: Some(duration - 4_000),
                    fade_out_ms: Some(3000),
                    gain_db: -1.5,
                    ..Default::default()
                },
                added_at: now - added,
                updated_at: now - updated,
                last_played_at: Some(now - played),
                play_count,
                ..item_in(id, category, duration)
            };
            if category.id == 1 && id % 3 == 0 {
                self.members.insert((1, id));
            }
            if year >= 2024 && id % 4 == 0 {
                self.members.insert((2, id));
            }
            self.items.insert(id, item);
        }
        for &(title, seconds, category, kind) in IMAGING {
            let id = self.new_id();
            let duration = seconds * 1000;
            let Some(category) = self.category(category) else { continue };
            let updated = hours(rng.next_range(1, 48).into());
            let play_count = rng.next_range(50, 900);
            let artist = match kind {
                ItemKind::Ad => "Pub",
                ItemKind::News => "Info",
                _ => "Radio Démo",
            };
            let item = MediaDetailDto {
                kind,
                title: title.to_owned(),
                artist: artist.to_owned(),
                file_path: file(id),
                file_size: 800_000,
                sample_rate: Some(48_000),
                codec: owned("wav"),
                loudness_lufs: Some(-16.0),
                loudness_range_lu: Some(3.0),
                true_peak_dbtp: Some(-1.0),
                replay_gain_db: Some(0.0),
                analyzed_at: Some(now - days(60)),
                cues: CuePointsDto {
                    cue_out_ms: Some(duration),
                    segue_ms: Some(duration - 500),
                    fade_out_ms: Some(200),
                    ..Default::default()
                },
                added_at: now - days(200),
                updated_at: now - updated,
                last_played_at: Some(now - hours(1)),
                play_count,
                ..item_in(id, category, duration)
            };
            self.items.insert(id, item);
        }
    }

    /// La categorie `category` est-elle `root` ou l'une de ses sous-categories ?
    fn in_category(&self, category: Option<i32>, root: i32) -> bool {
        std::iter::successors(category, |id| self.category(*id)?.parent_id)
            .take(32)
            .any(|id| id == root)
    }

    fn also_in_category(&self, d: &MediaDetailDto, root: i32) -> bool {
        secondary(d).iter().any(|s| self.in_category(Some(*s), root))
    }

    /// La categorie `category` admet-elle un element de cette nature en secondaire ?
    fn admits(&self, kind: ItemKind, category: i32) -> bool {
        self.category(category)
            .is_none_or(|c| media_category_rules::can_also_belong(kind, c.kind))
    }

    /// Categories secondaires gardees par un element range dans `primary` avec cette nature, et le nombre de celles que la nature n'admet plus.
    fn kept_secondary(&self, d: &MediaDetailDto, primary: Option<i32>, kind: ItemKind) -> (Option<Vec<i32>>, i32) {
        let others = secondary(d).iter().copied().filter(|s| Some(*s) != primary);
        let (kept, gone): (Vec<_>, Vec<_>) = others.partition(|s| self.admits(kind, *s));
        (Some(kept), count(gone.len()))
    }

    fn tree(&self) -> MediaTreeDto {
        let live: Vec<_> = self.items.values().filter(|m| !m.is_missing && m.is_enabled).collect();
        let total = count(live.len());
        let node = |key: &str, parent: Option<&str>, label: &str, count: i32| MediaTreeNodeDto {
            key: key.to_owned(),
            parent_key: parent.map(str::to_owned),
            label: label.to_owned(),
            count,
            ..Default::default()
        };
        let filtered = |key: &str, label: &str, count: i32| MediaTreeNodeDto {
            filter: owned(key),
            ..node(key, Some("special"), label, count)
        };
        let ranked = count(live.iter().filter(|m| m.category_id.is_some()).count());
        let mut nodes = vec![
            MediaTreeNodeDto {
                filter: owned("live"),
                ..node("all", None, "Tout", total)
            },
            node("categories", None, "Catégories", ranked),
        ];
        for c in &self.categories {
            // Comme le serveur, un dossier compte ses sous-dossiers.
            let (inside, outside): (Vec<&MediaDetailDto>, Vec<&MediaDetailDto>) =
                live.iter().copied().partition(|m| self.in_category(m.category_id, c.id));
            let parent = c.parent_id.map_or("categories".to_owned(), |p| format!("cat:{p}"));
            nodes.push(MediaTreeNodeDto {
                category_id: Some(c.id),
                color: c.color.clone(),
                secondary_count: count(outside.iter().filter(|m| self.also_in_category(m, c.id)).count()),
                ..node(
                    &format!("cat:{}", c.id),
                    Some(&parent),
                    &format!("{} · {}", c.code, c.name),
                    count(inside.len()),
                )
            });
        }
        nodes.push(node("folders", None, "Dossiers", count(self.members.len())));
        for f in &self.folders {
            let parent = f.parent_id.map_or("folders".to_owned(), |p| format!("fol:{p}"));
            let members = self.members.iter().filter(|(folder, _)| *folder == f.id).count();
            nodes.push(MediaTreeNodeDto {
                folder_id: Some(f.id),
                ..node(&format!("fol:{}", f.id), Some(&parent), &f.name, count(members))
            });
        }
        nodes.push(node("kinds", None, "Types", total));
        let mut kinds: Vec<_> = live.iter().map(|m| m.kind).collect();
        kinds.sort_by_key(|k| k.value());
        for same in kinds.chunk_by(|a, b| a == b) {
            nodes.push(MediaTreeNodeDto {
                kind: Some(same[0]),
                ..node(&format!("kind:{}", same[0]), Some("kinds"), kind_label(same[0]), count(same.len()))
            });
        }
        let missing = count(self.items.values().filter(|m| m.is_missing).count());
        let disabled = count(self.items.values().filter(|m| !m.is_enabled && !m.is_missing).count());
        let week = (self.clock)() - days(7);
        let recent = count(self.items.values().filter(|m| m.added_at >= week).count());
        nodes.push(node("special", None, "États", missing + disabled));
        nodes.push(filtered("recent", "Ajoutés depuis 7 jours", recent));
        nodes.push(filtered("missing", "Fichiers manquants", missing));
        nodes.push(filtered("trash", "Hors diffusion (ancienne corbeille)", disabled));
        MediaTreeDto {
            station_id: 1,
            total,
            nodes,
        }
    }

    fn page(&self, q: &MediaQueryDto) -> MediaPageDto {
        let now = (self.clock)();
        let filter = q.filter.as_deref();
        let words = text::upper(q.text.as_deref().unwrap_or_default());
        let words: Vec<_> = if text::is_blank(Some(&words)) {
            Vec::new()
        } else {
            words.split(' ').filter(|w| !w.is_empty()).collect()
        };
        let wanted = |m: &MediaDetailDto| {
            (match filter {
                Some("missing") => m.is_missing,
                Some("disabled" | "trash") => !m.is_enabled,
                Some("expired") => m.end_date.is_some_and(|end| end < now),
                Some("recent") => m.added_at >= now - days(7),
                Some("all") => true,
                _ => !m.is_missing && m.is_enabled,
            }) && q.kind.is_none_or(|k| m.kind == k)
                && q.category_id
                    .is_none_or(|c| self.in_category(m.category_id, c) || (q.include_secondary && self.also_in_category(m, c)))
                && q.folder_id.is_none_or(|f| self.members.contains(&(f, m.id)))
                && (words.is_empty() || {
                    let hay = text::upper(&format!("{} {} {}", m.artist, m.title, m.album.as_deref().unwrap_or_default()));
                    words.iter().all(|w| hay.contains(w))
                })
        };
        let order_by = q.order_by.as_deref().unwrap_or_default();
        let mut found: Vec<_> = self
            .items
            .values()
            .filter(|m| wanted(m))
            .map(|m| (sort_key(m, order_by), m))
            .collect();
        // Tri stable dans les deux sens.
        found.sort_by(|(a, _), (b, _)| if q.descending { b.cmp(a) } else { a.cmp(b) });
        let page = found
            .iter()
            .skip(usize::try_from(q.skip).unwrap_or(0))
            .take(usize::try_from(q.take).unwrap_or(0));
        MediaPageDto {
            total: count(found.len()),
            skip: q.skip,
            items: page.map(|(_, m)| to_item(m)).collect(),
        }
    }

    fn history(&self, id: i64, take: i32) -> Option<MediaHistoryDto> {
        let d = self.items.get(&id)?;
        let now = (self.clock)();
        let mut rng = DotnetRandom::new(id as i32);
        let mut at = d.last_played_at.unwrap_or(now - days(3));
        let mut entries = Vec::new();
        for i in 0..take.min(d.play_count).min(25) {
            let from_client = i % 5 == 0;
            entries.push(MediaHistoryEntryDto {
                started_at_utc: at,
                ended_at_utc: Some(at.add_ms(d.duration_ms.into())),
                played_ms: d.duration_ms - rng.next_range(0, 4000),
                source: if from_client { "client" } else { "server" }.to_owned(),
                holder_name: if from_client { "Studio 1" } else { "" }.to_owned(),
                note: None,
            });
            at = at - hours(rng.next_range(6, 40).into());
        }
        let since = |n: i64| count(entries.iter().filter(|e| e.started_at_utc >= now - days(n)).count());
        Some(MediaHistoryDto {
            media_item_id: id,
            play_count: d.play_count,
            last_played_at_utc: d.last_played_at,
            last7_days: since(7),
            last30_days: since(30),
            entries,
        })
    }

    fn update(&mut self, id: i64, r: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        let Some(d) = self.items.get(&id) else {
            return invalid(format!("Élément #{id} introuvable"));
        };
        if text::is_blank(Some(&r.title)) {
            return invalid("Le titre est obligatoire");
        }
        // Comme le serveur (contrat 1.33) : la fiche ne touche pas aux categories secondaires, sauf celle qui devient principale et celles que la nature n'admet plus.
        let (kept, _) = self.kept_secondary(d, r.category_id, r.kind);
        let updated = MediaDetailDto {
            title: r.title.trim().to_owned(),
            artist: r.artist.trim().to_owned(),
            album: r.album.clone(),
            album_artist: r.album_artist.clone(),
            year: r.year,
            genre: r.genre.clone(),
            label: r.label.clone(),
            publisher: r.publisher.clone(),
            author: r.author.clone(),
            composer: r.composer.clone(),
            isrc: r.isrc.clone(),
            language: r.language.clone(),
            bpm: r.bpm,
            mood: r.mood.clone(),
            energy: r.energy,
            comment: r.comment.clone(),
            kind: r.kind,
            category_id: r.category_id,
            category_name: r.category_id.and_then(|c| self.category(c)).map(|c| c.name.clone()),
            secondary_category_ids: kept,
            is_enabled: r.is_enabled,
            start_date: r.start_date,
            end_date: r.end_date,
            daypart_hours_mask: r.daypart_hours_mask,
            daypart_days_mask: r.daypart_days_mask,
            gain_override_db: r.gain_override_db,
            updated_at: (self.clock)(),
            week_mask: week_masks::normalize(r.week_mask.as_deref()).map(str::to_owned),
            ..d.clone()
        };
        self.items.insert(id, updated.clone());
        Ok(updated)
    }

    fn known_upload(&self, file_name: &str) -> Option<MediaUploadResultDto> {
        let existing = self
            .items
            .values()
            .find(|m| text::eq_ignore_case(base_name(&m.file_path), file_name))?;
        Some(MediaUploadResultDto {
            item: existing.clone(),
            created: false,
            stored_path: existing.file_path.clone(),
            warning: if existing.is_enabled {
                None
            } else {
                owned("la fiche existante est hors diffusion")
            },
        })
    }

    fn add_upload(&mut self, category: &CategoryDto, file_name: &str, r: &MediaUploadRequest, duration_ms: i32) -> MediaUploadResultDto {
        let (mut artist, mut title) = guess_tags(file_name);
        if !r.keep_file_tags {
            let asked = |field: &Option<String>| field.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
            title = asked(&r.title).unwrap_or(title);
            artist = asked(&r.artist).unwrap_or(artist);
        }
        let id = self.new_id();
        let now = (self.clock)();
        let stored = format!("/srv/audio/demo/{}/{file_name}", category.code.to_lowercase());
        let item = MediaDetailDto {
            title,
            artist,
            file_path: stored.clone(),
            file_size: r.length,
            sample_rate: Some(44_100),
            codec: Some(extension(file_name).to_lowercase()),
            cues: CuePointsDto {
                cue_out_ms: Some(duration_ms),
                segue_ms: Some((duration_ms - 3000).max(0)),
                fade_out_ms: Some(2000),
                ..Default::default()
            },
            added_at: now,
            updated_at: now,
            ..item_in(id, category, duration_ms)
        };
        self.items.insert(id, item.clone());
        MediaUploadResultDto {
            item,
            created: true,
            stored_path: stored,
            warning: if duration_ms < 5000 {
                owned("fichier très court (moins de 5 s)")
            } else {
                None
            },
        }
    }

    fn delete(&mut self, request: &MediaDeleteRequest) -> Result<MediaDeleteResultDto> {
        if !self.options.deletes_for_good {
            return too_old("ce serveur est trop ancien pour supprimer (contrat 1.24 requis) : mettez-le à jour.");
        }
        self.delete_calls += 1;
        let ids = distinct(&request.ids);
        if ids.is_empty() {
            return invalid("Aucun élément à supprimer.");
        }
        let refusals = &self.options.delete_refusals;
        let known: Vec<_> = ids.iter().filter_map(|id| self.items.get(id)).collect();
        let ignored = count(ids.len() - known.len());
        let refused: Vec<_> = known
            .iter()
            .filter_map(|d| {
                Some(MediaDeleteRefusalDto {
                    id: d.id,
                    label: label(d),
                    reason: refusals.get(&d.id)?.clone(),
                })
            })
            .collect();
        let deletable: Vec<_> = known.into_iter().filter(|d| !refusals.contains_key(&d.id)).collect();
        let n = count(deletable.len());
        if !request.confirmed {
            let single = if let [one] = deletable[..] { Some(label(one)) } else { None };
            return Ok(MediaDeleteResultDto {
                deletable: n,
                ignored,
                confirm_question: (n > 0).then(|| media_delete_rules::question(n, single.as_deref())),
                confirm_detail: (n > 0).then(|| media_delete_rules::detail(n, 0, &refused, 0)),
                refused,
                ..Default::default()
            });
        }
        let deleted: Vec<_> = deletable
            .into_iter()
            .map(|d| MediaDeletedDto {
                id: d.id,
                label: label(d),
                file_path: d.file_path.clone(),
                file: MediaFileOutcome::Deleted,
            })
            .collect();
        for d in &deleted {
            self.items.shift_remove(&d.id);
            self.members.retain(|(_, item)| *item != d.id);
        }
        Ok(MediaDeleteResultDto {
            applied: true,
            deletable: n,
            ignored,
            refused,
            deleted,
            ..Default::default()
        })
    }

    fn set_enabled(&mut self, id: i64, enabled: bool) -> bool {
        let now = (self.clock)();
        let Some(d) = self.items.get_mut(&id).filter(|d| d.is_enabled != enabled) else {
            return false;
        };
        d.is_enabled = enabled;
        d.updated_at = now;
        true
    }

    fn move_media(&mut self, r: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        self.move_calls += 1;
        let ids = distinct(&r.ids);
        if ids.is_empty() {
            return invalid("Aucun élément à déplacer.");
        }
        let category = match r.category_id {
            Some(c) => Some(
                self.category(c)
                    .cloned()
                    .ok_or_else(|| Error::InvalidArgument(format!("Catégorie n° {c} inconnue.")))?,
            ),
            None => None,
        };
        for f in [r.folder_id, r.from_folder_id].into_iter().flatten() {
            if self.folder(f).is_none() {
                return invalid(format!("Dossier n° {f} inconnu."));
            }
        }
        let known: Vec<_> = ids.iter().copied().filter(|id| self.items.contains_key(id)).collect();
        let ignored = count(ids.len() - known.len());
        if let Some(category) = &category
            && !r.confirmed
            && count(known.len()) >= media_move_rules::CONFIRM_THRESHOLD
        {
            return Ok(MediaMoveResultDto {
                ignored,
                confirm_question: Some(format!("Déplacer ces {} éléments vers « {} » ?", known.len(), category.name)),
                confirm_detail: owned(
                    "Les fichiers ne bougent pas sur le disque ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.",
                ),
                ..Default::default()
            });
        }
        let mut moved = HashSet::new();
        let mut kind_changed = 0;
        let mut groups: IndexMap<(Option<i32>, i32), MediaMoveUndoGroupDto> = IndexMap::new();
        let mut was_secondary = Vec::new();
        let mut secondary_removed = 0;
        if let Some(category) = &category {
            let elsewhere: Vec<_> = known
                .iter()
                .filter_map(|id| self.items.get(id))
                .filter(|d| d.category_id != Some(category.id))
                .cloned()
                .collect();
            for d in elsewhere {
                let group = groups
                    .entry((d.category_id, d.kind.value()))
                    .or_insert_with(|| MediaMoveUndoGroupDto {
                        category_id: d.category_id,
                        kind: d.kind,
                        ids: Vec::new(),
                    });
                group.ids.push(d.id);
            }
            // Dans l'ordre des groupes, comme l'annulation les rendra.
            let now = (self.clock)();
            for id in groups.values().flat_map(|g| g.ids.clone()).collect::<Vec<_>>() {
                let Some(d) = self.items.get(&id) else { continue };
                let kind = media_move_rules::kind_after_move(d.kind, category.kind);
                if kind != d.kind {
                    kind_changed += 1;
                }
                // Devenue principale : la ligne secondaire part, l'annulation la rend.
                if secondary(d).contains(&category.id) {
                    was_secondary.push(id);
                }
                let (kept, gone) = self.kept_secondary(d, Some(category.id), kind);
                secondary_removed += gone;
                if let Some(d) = self.items.get_mut(&id) {
                    d.category_id = Some(category.id);
                    d.category_name = Some(category.name.clone());
                    d.kind = kind;
                    d.updated_at = now;
                    d.secondary_category_ids = kept;
                }
                moved.insert(id);
            }
        }
        let mut touched = Vec::new();
        for (folder, add) in [(r.folder_id, true), (r.from_folder_id, false)] {
            let ids: Vec<i64> = match folder {
                Some(f) => known.iter().copied().filter(|id| self.set_member(f, *id, add)).collect(),
                None => Vec::new(),
            };
            moved.extend(&ids);
            touched.push(ids);
        }
        let folder_removed = touched.pop().unwrap_or_default();
        let folder_added = touched.pop().unwrap_or_default();
        let undo = (!moved.is_empty()).then(|| MediaMoveUndoDto {
            categories: groups.into_values().collect(),
            folder_id: r.folder_id,
            folder_added,
            from_folder_id: r.from_folder_id,
            folder_removed,
            secondary_category_id: category.filter(|_| !was_secondary.is_empty()).map(|c| c.id),
            was_secondary: (!was_secondary.is_empty()).then_some(was_secondary),
        });
        Ok(MediaMoveResultDto {
            applied: true,
            moved: count(moved.len()),
            unchanged: count(known.len() - moved.len()),
            ignored,
            kind_changed,
            undo,
            secondary_removed,
            ..Default::default()
        })
    }

    /// Range l'element dans le dossier ou l'en sort ; vrai si cela change quelque chose.
    fn set_member(&mut self, folder: i32, item: i64, inside: bool) -> bool {
        if inside {
            self.members.insert((folder, item))
        } else {
            self.members.remove(&(folder, item))
        }
    }

    fn undo_move(&mut self, undo: &MediaMoveUndoDto) -> MediaMoveResultDto {
        let mut moved = 0;
        let mut secondary_removed = 0;
        for g in &undo.categories {
            let name = g.category_id.and_then(|c| self.category(c)).map(|c| c.name.clone());
            for id in &g.ids {
                let Some(d) = self.items.get(id) else { continue };
                let (kept, gone) = self.kept_secondary(d, g.category_id, g.kind);
                secondary_removed += gone;
                if let Some(d) = self.items.get_mut(id) {
                    d.category_id = g.category_id;
                    d.category_name = name.clone();
                    d.kind = g.kind;
                    d.secondary_category_ids = kept;
                }
                moved += 1;
            }
        }
        if let (Some(back), Some(was)) = (undo.secondary_category_id, &undo.was_secondary) {
            for id in was {
                if let Some(d) = self.items.get_mut(id)
                    && d.category_id != Some(back)
                    && !secondary(d).contains(&back)
                {
                    d.secondary_category_ids.get_or_insert_default().push(back);
                }
            }
        }
        for (folder, ids, inside) in [
            (undo.folder_id, &undo.folder_added, false),
            (undo.from_folder_id, &undo.folder_removed, true),
        ] {
            if let Some(folder) = folder {
                moved += count(ids.iter().filter(|id| self.set_member(folder, **id, inside)).count());
            }
        }
        MediaMoveResultDto {
            applied: true,
            moved,
            secondary_removed,
            ..Default::default()
        }
    }

    /// Comme le serveur : a la racine ou sous un dossier, nom unique dans son parent (chemin unique).
    fn create_folder(&mut self, name: &str, parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        let name = name.trim();
        if name.is_empty() {
            return invalid("Nom du dossier obligatoire.");
        }
        if name.contains('/') {
            return invalid("Le nom d'un dossier ne contient pas de « / ».");
        }
        let parent = self.parent_folder(parent_id)?;
        let path = path_under(parent, name);
        if self.folders.iter().any(|f| text::eq_ignore_case(&f.path, &path)) {
            return conflict(format!("Le dossier « {name} » existe déjà."));
        }
        let folder = VirtualFolderDto {
            id: self.next_folder_id,
            station_id: 1,
            parent_id,
            name: name.to_owned(),
            path,
        };
        self.next_folder_id += 1;
        self.folders.push(folder.clone());
        Ok(folder)
    }

    fn parent_folder(&self, id: Option<i32>) -> Result<Option<&VirtualFolderDto>> {
        match id {
            Some(p) => match self.folder(p) {
                None => invalid(format!("Dossier n° {p} inconnu pour cette station.")),
                found => Ok(found),
            },
            None => Ok(None),
        }
    }

    /// Memes refus et memes phrases que le serveur, sous-arbre suivi par ses parents et chemins recalcules. La demonstration n'a pas d'horloge qui tire dans un dossier : jamais
    /// de question a poser.
    fn move_folder(&mut self, folder_id: i32, parent_id: Option<i32>) -> Result<VirtualFolderMoveResultDto> {
        if !self.options.knows_folder_move {
            return too_old("ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.");
        }
        let done = |folder: VirtualFolderDto| VirtualFolderMoveResultDto {
            applied: true,
            folder: Some(folder),
            ..Default::default()
        };
        let Some(row) = self.folder(folder_id).cloned() else {
            return invalid(format!("dossier inconnu : Dossier n° {folder_id} inconnu pour cette station."));
        };
        let parent = self.parent_folder(parent_id)?;
        if virtual_folder_move_rules::is_inside_itself(folder_id, parent_id, |id| self.folder(id)?.parent_id) {
            return conflict(virtual_folder_move_rules::into_itself(&row.name));
        }
        if row.parent_id == parent_id {
            return Ok(done(row));
        }
        let new_path = path_under(parent, &row.name);
        // Le dossier, puis ses descendants par niveau, avec leur nouveau chemin.
        let mut paths = IndexMap::from([(folder_id, new_path.clone())]);
        let mut level = 0;
        while let Some((&id, path)) = paths.get_index(level) {
            let path = path.clone();
            for f in self.folders.iter().filter(|f| f.parent_id == Some(id)) {
                paths.entry(f.id).or_insert_with(|| format!("{path}/{}", f.name));
            }
            level += 1;
        }
        if self
            .folders
            .iter()
            .any(|f| !paths.contains_key(&f.id) && text::eq_ignore_case(&f.path, &new_path))
        {
            let place = parent.map_or("la racine des dossiers".to_owned(), |p| format!("« {} »", p.name));
            return conflict(format!("Le dossier « {} » existe déjà dans {place}.", row.name));
        }
        for f in &mut self.folders {
            if let Some(path) = paths.get(&f.id) {
                f.path.clone_from(path);
            }
        }
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == folder_id) {
            f.parent_id = parent_id;
        }
        Ok(done(VirtualFolderDto {
            parent_id,
            path: new_path,
            ..row
        }))
    }

    fn delete_folder(&mut self, folder_id: i32) -> Result<bool> {
        if let Some(row) = self.folder(folder_id)
            && self.folders.iter().any(|f| f.parent_id == Some(folder_id))
        {
            return conflict(format!("Le dossier « {} » a des sous-dossiers : supprimez-les d'abord.", row.name));
        }
        self.members.retain(|(folder, _)| *folder != folder_id);
        let before = self.folders.len();
        self.folders.retain(|f| f.id != folder_id);
        Ok(self.folders.len() < before)
    }

    fn set_secondary_category(&mut self, r: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        if !self.options.knows_secondary_categories {
            return too_old(
                "ce serveur est trop ancien pour ranger un titre dans plusieurs catégories (contrat 1.33 requis) : mettez-le à jour.",
            );
        }
        self.secondary_calls += 1;
        let ids = distinct(&r.ids);
        if ids.is_empty() {
            return invalid("Aucun élément choisi.");
        }
        let Some(category) = self.categories.iter().find(|c| c.id == r.category_id) else {
            return invalid(format!("Catégorie n° {} inconnue pour cette station.", r.category_id));
        };
        let mut result = MediaCategoryMembershipResultDto::default();
        let mut changed_ids = Vec::new();
        for id in &ids {
            let Some(d) = self.items.get_mut(id) else {
                result.ignored += 1;
                continue;
            };
            let present = secondary(d).contains(&category.id);
            let refusal = if d.category_id == Some(category.id) {
                Some(if r.remove {
                    media_category_rules::REFUSED_PRIMARY
                } else {
                    media_category_rules::REFUSED_ALREADY_PRIMARY
                })
            } else if r.remove || present {
                None
            } else if d.category_id.is_none() {
                Some(media_category_rules::REFUSED_NO_PRIMARY)
            } else if !media_category_rules::can_also_belong(d.kind, category.kind) {
                Some(media_category_rules::REFUSED_KIND)
            } else {
                None
            };
            if let Some(reason) = refusal {
                result.refused.push(MediaCategoryRefusalDto {
                    id: *id,
                    label: label(d),
                    reason: reason.to_owned(),
                });
            } else if present != r.remove {
                result.unchanged += 1;
            } else {
                let list = d.secondary_category_ids.get_or_insert_default();
                if r.remove {
                    list.retain(|s| *s != category.id);
                } else {
                    list.push(category.id);
                }
                changed_ids.push(*id);
            }
        }
        result.changed = count(changed_ids.len());
        result.changed_ids = Some(changed_ids);
        Ok(result)
    }

    /// Dans l'ordre du serveur : elements ranges dedans (manquants et hors diffusion compris), sous-categories, puis ce que les tests ajoutent.
    fn delete_blockers(&self, c: &CategoryDto) -> Vec<String> {
        let mut reasons = Vec::new();
        let items = self.items.values().filter(|m| m.category_id == Some(c.id)).count();
        if items > 0 {
            reasons.push(category_rules::has_items(&c.code, items));
        }
        let also = self.items.values().filter(|m| secondary(m).contains(&c.id)).count();
        if also > 0 {
            reasons.push(category_rules::has_secondary_items(&c.code, also));
        }
        if self.categories.iter().any(|x| x.parent_id == Some(c.id)) {
            reasons.push(category_rules::has_children(&c.code));
        }
        reasons.extend(self.options.category_refusals.get(&c.id).cloned());
        reasons
    }

    fn create_category(&mut self, request: &CategoryCreateRequest) -> Result<CategoryDto> {
        let (code, name, color) = category_rules::clean(request)?;
        if self.categories.iter().any(|c| text::eq_ignore_case(&c.code, &code)) {
            return conflict(category_rules::duplicate(&code));
        }
        let category = CategoryDto {
            id: self.categories.iter().map(|c| c.id).max().unwrap_or(0) + 1,
            station_id: 1,
            code,
            name,
            kind: request.kind,
            color,
            parent_id: None,
            delete_blockers: None,
        };
        self.categories.push(category.clone());
        Ok(category)
    }

    /// Le serveur reverifie au moment de supprimer : une categorie remplie depuis la liste lue est refusee avec la premiere raison, comme un 409.
    fn delete_category(&mut self, category_id: i32) -> Result<CategoryDto> {
        if !self.options.deletes_categories {
            return too_old(CATEGORY_DELETE_TOO_OLD);
        }
        self.category_delete_calls += 1;
        let Some(at) = self.categories.iter().position(|c| c.id == category_id) else {
            return invalid(format!("Catégorie n° {category_id} inconnue."));
        };
        if let Some(reason) = self.delete_blockers(&self.categories[at]).into_iter().next() {
            return conflict(reason);
        }
        Ok(CategoryDto {
            delete_blockers: Some(Vec::new()),
            ..self.categories.remove(at)
        })
    }
}

fn path_under(parent: Option<&VirtualFolderDto>, name: &str) -> String {
    format!("{}/{name}", parent.map_or("", |p| p.path.trim_end_matches('/')))
}

#[async_trait]
impl MediaStore for DemoMediaStore {
    async fn tree(&self) -> Result<MediaTreeDto> {
        Ok(lock(&self.state).tree())
    }

    async fn page(&self, query: &MediaQueryDto) -> Result<MediaPageDto> {
        Ok(lock(&self.state).page(query))
    }

    async fn detail(&self, media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        Ok(lock(&self.state).items.get(&media_item_id).map(|d| MediaDetailDto {
            secondary_category_ids: Some(secondary(d).to_vec()),
            ..d.clone()
        }))
    }

    async fn history(&self, media_item_id: i64, take: i32) -> Result<Option<MediaHistoryDto>> {
        Ok(lock(&self.state).history(media_item_id, take))
    }

    async fn update(&self, media_item_id: i64, request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        lock(&self.state).update(media_item_id, request)
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        let state = lock(&self.state);
        let with_blockers = |c: &CategoryDto| CategoryDto {
            delete_blockers: state.options.deletes_categories.then(|| state.delete_blockers(c)),
            ..c.clone()
        };
        Ok(state.categories.iter().map(with_blockers).collect())
    }

    fn can_upload(&self) -> bool {
        true
    }

    fn can_delete_media(&self) -> bool {
        true
    }

    fn deletes_for_good(&self) -> bool {
        lock(&self.state).options.deletes_for_good
    }

    /// Dix paliers de progression (annulables), doublon si un element porte deja ce nom de fichier, sinon fiche creee dans la categorie demandee avec la duree du fichier quand il
    /// se lit (sinon estimee sur la taille) et artiste / titre tires du nom ou des champs fournis.
    async fn upload(
        &self,
        local_path: &Path,
        request: &MediaUploadRequest,
        progress: Option<&Progress<f64>>,
    ) -> Result<MediaUploadResultDto> {
        let category = lock(&self.state).category(request.category_id).cloned();
        let Some(category) = category else {
            return invalid(format!("Catégorie #{} inconnue", request.category_id));
        };
        let path = local_path.to_path_buf();
        if blocking(move || path.is_file()).await != Some(true) {
            return Err(Error::FileNotFound("Fichier introuvable sur ce poste".to_owned()));
        }
        for step in 1..=10 {
            self.upload_pause().await;
            report(progress, f64::from(step) / 10.0);
        }
        // Un envoi abandonne au dernier palier ne range rien.
        tokio::task::yield_now().await;
        let file_name = base_name(&request.file_name);
        if let Some(known) = lock(&self.state).known_upload(file_name) {
            return Ok(known);
        }
        self.upload_pause().await;
        let reader = self.duration_reader.clone().unwrap_or_else(|| Arc::new(wav_duration_ms));
        let path = local_path.to_string_lossy().into_owned();
        // Un lecteur qui echoue laisse la duree estimee.
        let duration_ms = blocking(move || reader(&path))
            .await
            .flatten()
            .unwrap_or_else(|| estimate_duration_ms(request.length));
        Ok(lock(&self.state).add_upload(&category, file_name, request, duration_ms))
    }

    async fn delete(&self, request: &MediaDeleteRequest) -> Result<MediaDeleteResultDto> {
        lock(&self.state).delete(request)
    }

    async fn disable(&self, media_item_id: i64) -> Result<bool> {
        Ok(lock(&self.state).set_enabled(media_item_id, false))
    }

    async fn restore(&self, media_item_id: i64) -> Result<bool> {
        Ok(lock(&self.state).set_enabled(media_item_id, true))
    }

    fn can_move_media(&self) -> bool {
        true
    }

    async fn move_media(&self, request: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        lock(&self.state).move_media(request)
    }

    async fn undo_move(&self, undo: &MediaMoveUndoDto) -> Result<MediaMoveResultDto> {
        Ok(lock(&self.state).undo_move(undo))
    }

    async fn create_folder(&self, name: &str, parent_id: Option<i32>) -> Result<VirtualFolderDto> {
        lock(&self.state).create_folder(name, parent_id)
    }

    fn can_move_folders(&self) -> bool {
        lock(&self.state).options.knows_folder_move
    }

    async fn move_folder(&self, folder_id: i32, parent_id: Option<i32>, _confirmed: bool) -> Result<VirtualFolderMoveResultDto> {
        lock(&self.state).move_folder(folder_id, parent_id)
    }

    async fn delete_folder(&self, folder_id: i32) -> Result<bool> {
        lock(&self.state).delete_folder(folder_id)
    }

    fn can_manage_categories(&self) -> bool {
        true
    }

    async fn create_category(&self, request: &CategoryCreateRequest) -> Result<CategoryDto> {
        lock(&self.state).create_category(request)
    }

    async fn delete_category(&self, category_id: i32) -> Result<CategoryDto> {
        lock(&self.state).delete_category(category_id)
    }

    fn has_secondary_categories(&self) -> bool {
        lock(&self.state).options.knows_secondary_categories
    }

    async fn set_secondary_category(&self, request: &MediaCategoryMembershipRequest) -> Result<MediaCategoryMembershipResultDto> {
        lock(&self.state).set_secondary_category(request)
    }
}

impl DemoMediaStore {
    async fn upload_pause(&self) {
        let pause = lock(&self.state).options.upload_step_delay;
        if pause.is_zero() {
            tokio::task::yield_now().await;
        } else {
            tokio::time::sleep(pause).await;
        }
    }
}
