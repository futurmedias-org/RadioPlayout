use std::{cell::OnceCell, collections::HashMap, fmt, rc::Rc};

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, ItemKind, MediaDetailDto, MediaItemDto};
use radio_ui::{bindable, model::Observable};

use crate::{
    local_time::to_local,
    numbers::{french_fixed, french_integer},
    services::category_order,
    text_order::TextKey,
    view_models::{ItemType, PlaylistItemFacts, PlaylistItemViewModel, category_tree_picker_view_model::type_label, item_type, time_text},
};

/// Ce que la fiche ne dit pas : sa categorie telle que la station la nomme, et la vue ou la ligne se montre.
#[derive(Debug, Clone, Default)]
pub struct RowPlace {
    pub category_name: String,
    /// Couleur « #RRGGBB » de la categorie (bande de gauche) ; `None` = couleur du type.
    pub category_color: Option<String>,
    /// Fiche desactivee (ancienne corbeille, migration) : ligne grisee, badge HORS DIFFUSION, pas d'insertion.
    pub is_disabled: bool,
    /// La ligne est dans la categorie affichee par une categorie secondaire, pas par sa categorie principale : marque « AUSSI ICI ».
    pub is_secondary_here: bool,
    /// Noms des categories secondaires, dans l'ordre de leur ajout.
    pub secondary_names: Vec<String>,
}

/// Une ligne de resultats. Immuable sauf l'indicateur de pre-ecoute ; ce que la liste affiche est calcule d'avance (des milliers de lignes).
pub struct MediaRowViewModel {
    dto: MediaItemDto,
    place: RowPlace,
    pub duration: TimeSpan,
    pub duration_text: String,
    pub intro: TimeSpan,
    pub intro_text: String,
    pub last_played_text: String,
    pub added_text: String,
    /// Date de fin passee (meme regle que le filtre « Périmés » de l'arbre) : le tirage ne la prend plus.
    pub is_expired: bool,
    /// Date de debut a venir : le tirage attend cette date.
    pub is_upcoming: bool,
    pub status_hint: String,
    /// Cles de tri de l'artiste, du titre et de l'album : faites au premier tri qui les demande, puis gardees.
    artist_title: OnceCell<(TextKey, TextKey)>,
    album_key: OnceCell<TextKey>,
    /// Vrai pendant la pre-ecoute de cette ligne (badge « PFL »).
    pub is_auditioning: Observable<bool>,
}

bindable!(MediaRowViewModel {
    fn id,
    fn type_,
    fn type_label,
    fn title,
    fn artist,
    fn album,
    fn year,
    fn year_text,
    duration_text,
    intro_text,
    fn category_name,
    fn category_color,
    fn is_secondary_here,
    fn has_secondary,
    fn show_secondary_count,
    fn secondary_count_text,
    fn category_hint,
    last_played_text,
    fn play_count,
    fn is_missing,
    fn is_disabled,
    fn is_analyzed,
    is_expired,
    is_upcoming,
    fn show_expired,
    fn show_upcoming,
    fn show_unanalyzed,
    fn never_played,
    status_hint,
    fn file_path,
    fn outro_text,
    fn intro_outro_text,
    added_text,
    fn file_duration_text,
    fn loudness_text,
    fn play_count_text,
    fn headline,
    fn sub_headline,
    is_auditioning
});

impl fmt::Debug for MediaRowViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaRowViewModel({} {})", self.dto.id, self.dto.title)
    }
}

fn from_ms(ms: i64) -> TimeSpan {
    TimeSpan::from_millis(ms.max(0))
}

fn day_text(date: DateTime) -> String {
    to_local(date).format("%d/%m/%Y").to_string()
}

impl MediaRowViewModel {
    pub fn new(dto: MediaItemDto, place: RowPlace, now: DateTime) -> Rc<Self> {
        let is_expired = dto.end_date.is_some_and(|end| end < now);
        let is_upcoming = !is_expired && dto.start_date.is_some_and(|start| start > now);
        let cue_in = i64::from(dto.cues.cue_in_ms);
        let duration = from_ms(i64::from(dto.cues.cue_out_ms.unwrap_or(dto.duration_ms)) - cue_in);
        let intro = from_ms(dto.cues.intro_end_ms.map_or(0, |end| i64::from(end) - cue_in));
        let status_hint = if place.is_disabled {
            "Hors diffusion : jamais tiré ni diffusé · clic droit › Remettre en diffusion, ou Supprimer…".to_owned()
        } else if dto.is_missing {
            "Fichier manquant : ne se programme pas".to_owned()
        } else if let Some(end) = dto.end_date.filter(|_| is_expired) {
            format!(
                "Périmé depuis le {} : ne se programme plus · changez la date de fin dans la fiche pour le remettre en rotation",
                day_text(end)
            )
        } else if let Some(start) = dto.start_date.filter(|_| is_upcoming) {
            format!("À venir : se programme à partir du {}", day_text(start))
        } else if dto.loudness_lufs.is_none() {
            "Sonie non mesurée : pas de gain de lecture, forme d'onde à générer".to_owned()
        } else {
            String::new()
        };
        Rc::new(Self {
            duration,
            duration_text: time_text::duration(duration),
            intro,
            intro_text: if intro > TimeSpan::ZERO {
                time_text::duration(intro)
            } else {
                String::new()
            },
            last_played_text: dto
                .last_played_at
                .map_or_else(|| "jamais".to_owned(), |at| to_local(at).format("%d/%m %H:%M").to_string()),
            added_text: day_text(dto.added_at),
            is_expired,
            is_upcoming,
            status_hint,
            artist_title: OnceCell::new(),
            album_key: OnceCell::new(),
            is_auditioning: Observable::default(),
            dto,
            place,
        })
    }

    pub fn dto(&self) -> &MediaItemDto {
        &self.dto
    }

    pub fn id(&self) -> i64 {
        self.dto.id
    }

    pub fn kind(&self) -> ItemKind {
        self.dto.kind
    }

    pub fn type_(&self) -> ItemType {
        item_type(self.dto.kind)
    }

    pub fn type_label(&self) -> &'static str {
        type_label(self.dto.kind)
    }

    pub fn title(&self) -> &str {
        &self.dto.title
    }

    pub fn artist(&self) -> &str {
        &self.dto.artist
    }

    pub fn album(&self) -> &str {
        self.dto.album.as_deref().unwrap_or_default()
    }

    pub fn year(&self) -> Option<i32> {
        self.dto.year
    }

    pub fn year_text(&self) -> String {
        self.dto.year.map(|year| year.to_string()).unwrap_or_default()
    }

    pub fn category_name(&self) -> &str {
        &self.place.category_name
    }

    pub fn category_color(&self) -> Option<String> {
        self.place.category_color.clone()
    }

    pub fn is_secondary_here(&self) -> bool {
        self.place.is_secondary_here
    }

    pub fn secondary_names(&self) -> &[String] {
        &self.place.secondary_names
    }

    pub fn has_secondary(&self) -> bool {
        !self.place.secondary_names.is_empty()
    }

    /// « +2 » apres le nom de la categorie principale, hors de la marque « AUSSI ICI ».
    pub fn show_secondary_count(&self) -> bool {
        self.has_secondary() && !self.is_secondary_here()
    }

    pub fn secondary_count_text(&self) -> String {
        format!("+{}", self.place.secondary_names.len())
    }

    /// Infobulle de la colonne Catégorie : la categorie principale et les autres.
    pub fn category_hint(&self) -> String {
        let (name, others) = (self.category_name(), self.place.secondary_names.join(", "));
        if !self.has_secondary() {
            name.to_owned()
        } else if self.is_secondary_here() {
            format!("Rangé dans « {name} », aussi dans cette catégorie · toutes ses catégories secondaires : {others}")
        } else {
            format!("Rangé dans « {name} » · aussi dans : {others}")
        }
    }

    pub fn play_count(&self) -> i32 {
        self.dto.play_count
    }

    pub fn is_missing(&self) -> bool {
        self.dto.is_missing
    }

    pub fn is_disabled(&self) -> bool {
        self.place.is_disabled
    }

    /// Faux tant que l'analyse de niveau n'a pas tourne : la ligne l'ecrit.
    pub fn is_analyzed(&self) -> bool {
        self.dto.loudness_lufs.is_some()
    }

    fn is_playable(&self) -> bool {
        !self.is_missing() && !self.is_disabled()
    }

    /// Un seul etat a la fois dans la colonne, le plus utile d'abord : hors diffusion ou manquant, puis periode, puis analyse.
    pub fn show_expired(&self) -> bool {
        self.is_expired && self.is_playable()
    }

    pub fn show_upcoming(&self) -> bool {
        self.is_upcoming && self.is_playable()
    }

    pub fn show_unanalyzed(&self) -> bool {
        !self.is_analyzed() && self.is_playable() && !self.is_expired && !self.is_upcoming
    }

    pub fn never_played(&self) -> bool {
        self.dto.play_count == 0
    }

    pub fn file_path(&self) -> &str {
        &self.dto.file_path
    }

    fn outro(&self) -> TimeSpan {
        let start = self
            .dto
            .cues
            .outro_start_ms
            .map(|start| i64::from(start) - i64::from(self.dto.cues.cue_in_ms));
        start.map(|start| self.duration - from_ms(start)).unwrap_or_default()
    }

    pub fn outro_text(&self) -> String {
        let has_outro = self.dto.cues.outro_start_ms.is_some_and(|start| start > self.dto.cues.cue_in_ms);
        if has_outro {
            time_text::duration(self.outro())
        } else {
            String::new()
        }
    }

    /// « intro 0:27 · outro 0:15 », ce qui existe seulement ; « aucune » sans l'un ni l'autre.
    pub fn intro_outro_text(&self) -> String {
        let outro = self.outro_text();
        let parts: Vec<_> = [("intro", self.intro_text.as_str()), ("outro", &outro)]
            .into_iter()
            .filter(|(_, text)| !text.is_empty())
            .map(|(what, text)| format!("{what} {text}"))
            .collect();
        if parts.is_empty() {
            "aucune".to_owned()
        } else {
            parts.join(" · ")
        }
    }

    pub fn file_duration_text(&self) -> String {
        time_text::duration(from_ms(self.dto.duration_ms.into()))
    }

    /// Sonie : « −12,2 LUFS », vrai signe moins et virgule.
    pub fn loudness_text(&self) -> String {
        match self.dto.loudness_lufs {
            Some(level) => format!(
                "{}{} LUFS",
                if level < 0.0 { time_text::MINUS } else { "" },
                french_fixed(level.abs(), 1)
            ),
            None => "non analysée".to_owned(),
        }
    }

    pub fn play_count_text(&self) -> String {
        match self.dto.play_count {
            0 => "jamais diffusé".to_owned(),
            1 => "1 passage".to_owned(),
            count => format!("{} passages", french_integer(count.into())),
        }
    }

    /// « Artiste — Titre » (le titre seul sans artiste).
    pub fn headline(&self) -> String {
        time_text::item_label(&self.dto.artist, &self.dto.title)
    }

    pub fn sub_headline(&self) -> String {
        let year = self.year_text();
        let parts = [self.album(), &year, self.category_name()];
        let parts: Vec<_> = parts.into_iter().filter(|part| !part.trim().is_empty()).collect();
        parts.join(" · ")
    }

    /// Ligne de playlist equivalente (pre-ecoute, insertion locale en demonstration).
    pub fn to_playlist_item(&self, id: i64) -> Rc<PlaylistItemViewModel> {
        PlaylistItemViewModel::of(PlaylistItemFacts {
            id,
            media_item_id: Some(self.dto.id),
            file_path: self.dto.file_path.clone(),
            type_: self.type_(),
            artist: self.dto.artist.clone(),
            title: self.dto.title.clone(),
            duration: self.duration,
            intro: self.intro,
            outro: self.outro(),
            category: self.place.category_name.clone(),
        })
    }

    fn artist_title(&self) -> &(TextKey, TextKey) {
        self.artist_title
            .get_or_init(|| (TextKey::new(&self.dto.artist), TextKey::new(&self.dto.title)))
    }

    fn album_key(&self) -> &TextKey {
        self.album_key.get_or_init(|| TextKey::new(self.album()))
    }
}

/// Ligne de liste construite depuis une fiche complete (fiche renvoyee par un ajout).
pub fn item_of(detail: &MediaDetailDto) -> MediaItemDto {
    MediaItemDto {
        id: detail.id,
        station_id: detail.station_id,
        kind: detail.kind,
        category_id: detail.category_id,
        title: detail.title.clone(),
        artist: detail.artist.clone(),
        album: detail.album.clone(),
        year: detail.year,
        duration_ms: detail.duration_ms,
        cues: detail.cues.clone(),
        loudness_lufs: detail.loudness_lufs,
        file_path: detail.file_path.clone(),
        is_missing: detail.is_missing,
        added_at: detail.added_at,
        last_played_at: detail.last_played_at,
        play_count: detail.play_count,
        start_date: detail.start_date,
        end_date: detail.end_date,
        secondary_category_ids: None,
    }
}

/// Tri local par colonne, artiste puis titre en depart : ce depart reste croissant quand la colonne est decroissante.
pub fn sort_rows(rows: &mut [Rc<MediaRowViewModel>], key: &str, descending: bool) {
    // Peu de categories pour beaucoup de lignes : leur rang se calcule une fois.
    let mut ranks: HashMap<String, usize> = HashMap::new();
    if key == "category" {
        let mut names: Vec<_> = rows.iter().map(|row| row.category_name().to_owned()).collect();
        names.sort_unstable();
        names.dedup();
        names.sort_by(|a, b| category_order::compare(a, b));
        ranks.extend(names.into_iter().enumerate().map(|(rank, name)| (name, rank)));
    }
    let rank = |row: &MediaRowViewModel| ranks.get(row.category_name());
    let last_played = |row: &MediaRowViewModel| row.dto.last_played_at.unwrap_or(DateTime::MIN);
    rows.sort_by(|a, b| {
        let by_artist = a.artist_title().cmp(b.artist_title());
        let first = match key {
            "title" => a.artist_title().1.cmp(&b.artist_title().1),
            "album" => a.album_key().cmp(b.album_key()),
            "duration" => a.duration.cmp(&b.duration),
            "intro" => a.intro.cmp(&b.intro),
            "year" => a.dto.year.unwrap_or(0).cmp(&b.dto.year.unwrap_or(0)),
            "category" => rank(a).cmp(&rank(b)),
            "lastplayed" => last_played(a).cmp(&last_played(b)),
            "playcount" => a.dto.play_count.cmp(&b.dto.play_count),
            "added" => a.dto.added_at.cmp(&b.dto.added_at),
            "kind" => a.dto.kind.value().cmp(&b.dto.kind.value()),
            _ => by_artist,
        };
        let first = if descending { first.reverse() } else { first };
        first.then(by_artist)
    });
}

/// Filtre rapide que le serveur ne connait pas : il s'applique aux lignes chargees.
pub fn matches_local(key: &str, row: &MediaRowViewModel) -> bool {
    match key {
        "unanalyzed" => !row.is_analyzed(),
        "neverplayed" => row.never_played(),
        _ => true,
    }
}
