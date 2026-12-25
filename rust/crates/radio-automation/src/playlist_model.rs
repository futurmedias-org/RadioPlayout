//! Porte de `PlaylistModel.cs`.
//!
//! En C#, la liste, les lecteurs du moteur et les ecrans tiennent la meme `PlaylistEntry` et la modifient sur place. Ici, [`PlaylistEntry`] est une valeur (une
//! copie, comme `Clone()` en C#) et [`EntryRef`] la ligne partagee : la playlist en tient une liste, le moteur garde celles de ses lecteurs, et une ligne retiree
//! de la liste vit tant qu'un lecteur la joue.

use std::fmt;
use std::sync::atomic::{AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_contracts::text::parse_int;
use radio_contracts::{CuePointsDto, DateTime, ItemKind, VoiceDuckDto, VoiceOverlayDto, cue_rules, voice_overlay_rules, wire_enum};

use crate::air_time;
use crate::clock::DateTimeSpans;
use crate::event::Event;
use crate::sync::lock;

wire_enum! {
    pub enum PlayoutMode { Auto = 0, Assist = 1, Live = 2 }
}

wire_enum! {
    pub enum EntryTiming { Normal = 0, Hard = 1, Soft = 2 }
}

wire_enum! {
    pub enum EntryStatus { Queued = 0, Loaded = 1, Playing = 2, Played = 3, Skipped = 4, Error = 5 }
}

wire_enum! {
    /// Origine d'une ligne de playlist (complement ADR-0011 du 2026-09-27) : decide de son sort quand une heure fixe arrive alors qu'elle est encore en attente
    /// devant elle. Log : sautee (reste de l'heure precedente) ; Manual : inseree a la main depuis un poste, elle passe apres l'heure fixe ; Filler : bouche-trou de
    /// l'automation, retire s'il n'a pas servi ; Other (actions, secours, anciennes lignes) : sautee.
    pub enum EntryOrigin { Other = 0, Log = 1, Manual = 2, Filler = 3 }
}

/// Une ligne de playlist (log). Copie figee des champs utiles de l'element : la playlist reste jouable si la base disparait. Les temps sont en millisecondes depuis
/// le debut du fichier.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaylistEntry {
    pub id: i64,
    pub media_item_id: Option<i64>,
    pub kind: ItemKind,
    pub title: String,
    pub artist: String,
    pub file_path: String,
    pub duration_ms: i32,
    /// Marqueurs de la ligne (copie des marqueurs effectifs du media, revisables par l'editeur de mix ou le voice tracking).
    pub cues: CuePointsDto,

    pub timing: EntryTiming,
    /// Heure imposee (UTC) pour Hard / Soft.
    pub fixed_time_utc: Option<DateTime>,
    pub fade_out_ms: i32,

    /// Origine de la ligne (log, insertion a la main, bouche-trou, autre).
    pub origin: EntryOrigin,
    /// Debut (UTC) de l'heure de log principale dont vient la ligne ; `None` hors log. Sert a inserer l'heure suivante a sa place.
    pub log_hour_utc: Option<DateTime>,
    /// Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 » (complement ADR-0011 du 2026-09-30) : le poste groupe ses lignes sous un
    /// en-tete ; `None` hors ecran. Pose au chargement d'une heure qui integre ses ecrans et par l'action InsertList.
    pub screen: Option<String>,

    /// Voix posee PENDANT la ligne (complement ADR-0014 du 2026-10-01) : jouee sur un player de voix du meme bus, a l'echantillon pres, la ligne baissee dessous ;
    /// aucun temps d'antenne ([`air_length`](Self::air_length) l'ignore). `None` = aucune.
    pub overlay: Option<VoiceOverlayDto>,
    /// Ligne voice track : baisse de ce qui joue sous la voix (fin du precedent, debut du suivant). `None` = comportement d'avant.
    pub duck: Option<VoiceDuckDto>,

    // Etat (ecrit par l'automation)
    pub status: EntryStatus,
    pub scheduled_at_utc: Option<DateTime>,
    pub started_at_utc: Option<DateTime>,
    pub ended_at_utc: Option<DateTime>,
    pub note: Option<String>,

    /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : instant UTC (horloge audio) ou le cue-in de la ligne a l'antenne aurait ete entendu, soit son
    /// depart reel moins le decalage de reprise ; position a l'instant t = t - `air_anchor_utc`. Tenu a jour a chaque transition (depart, reprise, fin de pause,
    /// arret propre), persiste avec la ligne. `None` tant que la ligne n'est pas partie.
    pub air_anchor_utc: Option<DateTime>,
    /// Instant de l'arret propre du moteur pendant que la ligne etait a l'antenne (SIGTERM : redemarrage, mise a jour) ; `None` sinon.
    pub air_stopped_at_utc: Option<DateTime>,
}

impl Default for PlaylistEntry {
    fn default() -> Self {
        PlaylistEntry {
            id: 0,
            media_item_id: None,
            kind: ItemKind::Music,
            title: String::new(),
            artist: String::new(),
            file_path: String::new(),
            duration_ms: 0,
            cues: CuePointsDto::default(),
            timing: EntryTiming::Normal,
            fixed_time_utc: None,
            fade_out_ms: 3000,
            origin: EntryOrigin::Other,
            log_hour_utc: None,
            screen: None,
            overlay: None,
            duck: None,
            status: EntryStatus::Queued,
            scheduled_at_utc: None,
            started_at_utc: None,
            ended_at_utc: None,
            note: None,
            air_anchor_utc: None,
            air_stopped_at_utc: None,
        }
    }
}

fn millis(ms: i32) -> TimeSpan {
    TimeSpan::from_millis(ms.into())
}

/// Marqueurs d'une ligne fabriquee par l'automation : du debut a `ms`, le suivant part a la fin.
fn plain_cues(ms: i32) -> CuePointsDto {
    CuePointsDto {
        cue_out_ms: Some(ms),
        segue_ms: Some(ms),
        ..CuePointsDto::default()
    }
}

impl PlaylistEntry {
    pub fn intro_ms(&self) -> Option<i32> {
        self.cues.intro_end_ms.map(|i| (i - self.cues.cue_in_ms).max(0))
    }

    pub fn cue_in_ms(&self) -> i32 {
        self.cues.cue_in_ms
    }

    pub fn cue_out_ms(&self) -> i32 {
        self.cues.cue_out_ms.unwrap_or(self.duration_ms)
    }

    /// Instant ou le suivant demarre : segue, sinon cue-out ([`air_time::next_start_ms`]).
    pub fn next_start_ms(&self) -> i32 {
        air_time::next_start_ms(&self.cues, self.duration_ms)
    }

    /// Temps d'antenne jusqu'au depart du suivant enchaine, 0 pour une commande ([`air_time::line_ms`], la meme mesure que le generateur).
    pub fn air_length(&self) -> TimeSpan {
        millis(air_time::line_ms(self.kind, Some(&self.file_path), &self.cues, self.duration_ms))
    }

    pub fn full_length(&self) -> TimeSpan {
        millis((self.cue_out_ms() - self.cue_in_ms()).max(0))
    }

    pub fn is_done(&self) -> bool {
        matches!(self.status, EntryStatus::Played | EntryStatus::Skipped | EntryStatus::Error)
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.status, EntryStatus::Queued | EntryStatus::Loaded)
    }

    /// Avance a appliquer a l'heure fixe pour que l'ancre (sinon le cue-in) tombe pile dessus.
    pub fn anchor_offset(&self) -> TimeSpan {
        millis(cue_rules::anchor_offset_ms(&self.cues))
    }

    /// Instant de depart effectif d'une heure fixe : `fixed_time_utc` moins l'avance d'ancre.
    pub fn hard_start_utc(&self) -> Option<DateTime> {
        self.fixed_time_utc.map(|f| f.minus(self.anchor_offset()))
    }

    /// Depart impose par l'heure de la ligne, pour [`air_time::next_start_at`] : avance d'ancre comprise pour une heure fixe seulement.
    pub fn imposed_start_utc(&self) -> Option<DateTime> {
        if self.timing == EntryTiming::Hard {
            self.hard_start_utc()
        } else {
            self.fixed_time_utc
        }
    }

    /// Boucle effective (tapis) : seulement pour les beds, quand LoopIn/LoopOut sont poses et coherents.
    pub fn has_loop(&self) -> bool {
        self.kind == ItemKind::Bed
            && self
                .cues
                .loop_in_ms
                .zip(self.cues.loop_out_ms)
                .is_some_and(|(i, o)| o > i.wrapping_add(100))
    }

    // ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

    pub const HOOK_SCHEME: &str = "hook:";

    /// Element a rendre : le chemin « hook:N » sera remplace par le montage des hooks des N prochains titres au prechargement.
    pub fn is_hook_placeholder(&self) -> bool {
        self.file_path.starts_with(Self::HOOK_SCHEME)
    }

    pub fn hook_count(&self) -> i32 {
        self.file_path
            .strip_prefix(Self::HOOK_SCHEME)
            .and_then(parse_int)
            .map_or(3, |n| n.clamp(1, 10))
    }

    // ------------------------------------------------------------------ « Commande » et « Flux » (ADR-0030)

    pub const COMMAND_SCHEME: &str = "command:";

    /// Ligne « Commande » : texte d'actions derriere « command: », executee quand son tour vient, jamais chargee dans un player.
    pub fn is_command(&self) -> bool {
        air_time::is_command(self.kind, Some(&self.file_path))
    }

    pub fn command_text(&self) -> &str {
        self.file_path.strip_prefix(Self::COMMAND_SCHEME).unwrap_or(&self.file_path)
    }

    /// Ligne « Flux » : le chemin est une URL, decodee par FFmpeg ; jamais verifiee comme un fichier.
    pub fn is_stream(&self) -> bool {
        self.kind == ItemKind::Stream || Self::is_url_path(Some(&self.file_path))
    }

    pub fn is_url_path(path: Option<&str>) -> bool {
        const SCHEMES: [&str; 7] = ["http://", "https://", "icecast://", "srt://", "rtmp://", "rtsp://", "udp://"];
        path.is_some_and(|p| {
            SCHEMES
                .iter()
                .any(|s| p.get(..s.len()).is_some_and(|head| head.eq_ignore_ascii_case(s)))
        })
    }

    pub fn command_entry(actions: &str, title: Option<&str>) -> Self {
        PlaylistEntry {
            kind: ItemKind::Command,
            title: title.unwrap_or("Commande").to_owned(),
            file_path: format!("{}{}", Self::COMMAND_SCHEME, actions.trim()),
            duration_ms: 0,
            cues: plain_cues(0),
            fade_out_ms: 0,
            ..Self::default()
        }
    }

    /// Duree nominale d'un flux quand rien ne la donne : une heure.
    pub const STREAM_MS: i32 = 3_600_000;

    pub fn stream_entry(url: &str, title: Option<&str>, duration_ms: i32) -> Self {
        PlaylistEntry {
            kind: ItemKind::Stream,
            title: title.unwrap_or(url).to_owned(),
            file_path: url.to_owned(),
            duration_ms,
            cues: plain_cues(duration_ms),
            fade_out_ms: 0,
            ..Self::default()
        }
    }

    pub const HOOK_COUNT: i32 = 3;
    pub const HOOK_NOMINAL_MS: i32 = 8000;

    /// Valeurs habituelles : [`HOOK_COUNT`](Self::HOOK_COUNT) extraits de [`HOOK_NOMINAL_MS`](Self::HOOK_NOMINAL_MS).
    pub fn hook_placeholder(count: i32, nominal_per_hook_ms: i32, title: Option<&str>) -> Self {
        let count = count.clamp(1, 10);
        let ms = count.wrapping_mul(nominal_per_hook_ms);
        PlaylistEntry {
            kind: ItemKind::Hook,
            title: title.unwrap_or("Extraits à venir").to_owned(),
            file_path: format!("{}{count}", Self::HOOK_SCHEME),
            duration_ms: ms,
            cues: plain_cues(ms),
            fade_out_ms: 0,
            ..Self::default()
        }
    }
}

impl fmt::Display for PlaylistEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} - {} [{}]", self.kind, self.artist, self.title, self.status)
    }
}

/// Une ligne lue ou modifiee sans savoir si elle est partagee ([`EntryRef`], la playlist vivante) ou copiee ([`PlaylistEntry`], un instantane) : les regles pures
/// (backtiming, gardes d'edition) valent pour les deux.
pub trait PlaylistRow {
    fn read<R>(&self, f: impl FnOnce(&PlaylistEntry) -> R) -> R;
    fn write<R>(&mut self, f: impl FnOnce(&mut PlaylistEntry) -> R) -> R;
}

impl PlaylistRow for PlaylistEntry {
    fn read<R>(&self, f: impl FnOnce(&PlaylistEntry) -> R) -> R {
        f(self)
    }

    fn write<R>(&mut self, f: impl FnOnce(&mut PlaylistEntry) -> R) -> R {
        f(self)
    }
}

impl PlaylistRow for EntryRef {
    fn read<R>(&self, f: impl FnOnce(&PlaylistEntry) -> R) -> R {
        self.with(f)
    }

    fn write<R>(&mut self, f: impl FnOnce(&mut PlaylistEntry) -> R) -> R {
        self.update(f)
    }
}

/// Ligne partagee : cloner la reference donne la meme ligne.
///
/// Chaque lecture prend un verrou tres court et rend une valeur ; aucune ne rend de garde. Ne pas relire la meme ligne depuis [`with`](Self::with) ou
/// [`update`](Self::update) : le verrou n'est pas reentrant.
#[derive(Clone)]
pub struct EntryRef(Arc<Mutex<PlaylistEntry>>);

macro_rules! getters {
    ($($(#[$meta:meta])* $name:ident: $t:ty;)*) => {$(
        $(#[$meta])*
        pub fn $name(&self) -> $t {
            self.with(|e| e.$name)
        }
    )*};
}

macro_rules! computed {
    ($($name:ident: $t:ty;)*) => {$(
        /// Voir la methode du meme nom de [`PlaylistEntry`].
        pub fn $name(&self) -> $t {
            self.with(|e| e.$name())
        }
    )*};
}

impl EntryRef {
    pub fn new(entry: PlaylistEntry) -> Self {
        EntryRef(Arc::new(Mutex::new(entry)))
    }

    pub fn with<R>(&self, f: impl FnOnce(&PlaylistEntry) -> R) -> R {
        f(&lock(&self.0))
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut PlaylistEntry) -> R) -> R {
        f(&mut lock(&self.0))
    }

    /// Copie de la ligne a cet instant (`Clone()` en C#).
    pub fn snapshot(&self) -> PlaylistEntry {
        self.with(PlaylistEntry::clone)
    }

    /// La meme ligne, pas seulement une ligne egale (`ReferenceEquals`).
    pub fn same(&self, other: &EntryRef) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    getters! {
        id: i64;
        media_item_id: Option<i64>;
        kind: ItemKind;
        duration_ms: i32;
        timing: EntryTiming;
        fixed_time_utc: Option<DateTime>;
        fade_out_ms: i32;
        origin: EntryOrigin;
        log_hour_utc: Option<DateTime>;
        status: EntryStatus;
        scheduled_at_utc: Option<DateTime>;
        started_at_utc: Option<DateTime>;
        ended_at_utc: Option<DateTime>;
        air_anchor_utc: Option<DateTime>;
        air_stopped_at_utc: Option<DateTime>;
    }

    computed! {
        next_start_ms: i32;
        air_length: TimeSpan;
        full_length: TimeSpan;
        is_done: bool;
        is_pending: bool;
        anchor_offset: TimeSpan;
        hard_start_utc: Option<DateTime>;
        has_loop: bool;
        is_hook_placeholder: bool;
        is_command: bool;
        is_stream: bool;
    }

    pub fn title(&self) -> String {
        self.with(|e| e.title.clone())
    }

    pub fn artist(&self) -> String {
        self.with(|e| e.artist.clone())
    }

    pub fn file_path(&self) -> String {
        self.with(|e| e.file_path.clone())
    }

    pub fn screen(&self) -> Option<String> {
        self.with(|e| e.screen.clone())
    }

    pub fn note(&self) -> Option<String> {
        self.with(|e| e.note.clone())
    }

    pub fn cues(&self) -> CuePointsDto {
        self.with(|e| e.cues.clone())
    }

    pub fn overlay(&self) -> Option<VoiceOverlayDto> {
        self.with(|e| e.overlay.clone())
    }

    pub fn duck(&self) -> Option<VoiceDuckDto> {
        self.with(|e| e.duck.clone())
    }

    pub fn set_status(&self, status: EntryStatus) {
        self.update(|e| e.status = status);
    }

    pub fn set_note(&self, note: impl Into<Option<String>>) {
        let note = note.into();
        self.update(|e| e.note = note);
    }
}

impl From<PlaylistEntry> for EntryRef {
    fn from(entry: PlaylistEntry) -> Self {
        EntryRef::new(entry)
    }
}

impl From<&EntryRef> for EntryRef {
    fn from(entry: &EntryRef) -> Self {
        entry.clone()
    }
}

impl fmt::Debug for EntryRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.with(|e| e.fmt(f))
    }
}

impl fmt::Display for EntryRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.with(|e| fmt::Display::fmt(e, f))
    }
}

/// Truncation : l'element qui joue a l'heure fixe sera coupe ; Gap : trou avant une heure imposee ; Overflow : l'element ne demarrera pas avant l'heure fixe (saute
/// a l'heure, ou apres elle s'il est insere a la main) ; MissingFile : fichier introuvable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    Truncation,
    Gap,
    Overflow,
    MissingFile,
}

/// Conflit de programmation remonte explicitement (jamais masque).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BacktimingConflict {
    pub kind: ConflictKind,
    pub entry_id: i64,
    pub message: String,
    pub amount: TimeSpan,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BacktimingResult {
    pub conflicts: Vec<BacktimingConflict>,
    pub offset_from_schedule: TimeSpan,
    pub end_of_playlist_utc: Option<DateTime>,
}

/// Playlist en memoire, thread-safe par verrou (jamais touchee par le thread audio). Toute modification incremente [`version`](Self::version) et leve
/// [`changed`](Self::changed), hors verrou.
///
/// Le verrou n'est pas reentrant, a la difference de celui du C# : depuis [`with`](Self::with), [`mutate`](Self::mutate) ou un predicat, travailler sur la liste
/// recue et n'appeler aucune autre methode de la playlist, sauf [`new_id`](Self::new_id) et [`version`](Self::version).
#[derive(Default)]
pub struct Playlist {
    entries: Mutex<Vec<EntryRef>>,
    last_id: AtomicI64,
    version: AtomicI32,
    /// La liste a change.
    pub changed: Event<()>,
}

impl fmt::Debug for Playlist {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Playlist")
            .field("entries", &*lock(&self.entries))
            .field("version", &self.version())
            .finish_non_exhaustive()
    }
}

fn index_of(list: &[EntryRef], id: i64) -> Option<usize> {
    list.iter().position(|e| e.id() == id)
}

fn first_pending(list: &[EntryRef]) -> Option<usize> {
    list.iter().position(EntryRef::is_pending)
}

/// `List.RemoveAll` : nombre de lignes retirees.
fn remove_all(list: &mut Vec<EntryRef>, predicate: impl Fn(&EntryRef) -> bool) -> usize {
    let before = list.len();
    list.retain(|e| !predicate(e));
    before - list.len()
}

impl Playlist {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn version(&self) -> i32 {
        self.version.load(Ordering::Acquire)
    }

    /// Copies des lignes a cet instant.
    pub fn snapshot(&self) -> Vec<PlaylistEntry> {
        self.with(|list| list.iter().map(EntryRef::snapshot).collect())
    }

    /// Acces sous verrou pour l'automation (lecture + mutation coherentes). Ne change pas la version : apres une modification de la liste, appeler
    /// [`touch`](Self::touch) une fois le verrou rendu.
    pub fn with<T>(&self, action: impl FnOnce(&mut Vec<EntryRef>) -> T) -> T {
        action(&mut lock(&self.entries))
    }

    pub fn mutate<T>(&self, action: impl FnOnce(&mut Vec<EntryRef>) -> T) -> T {
        let result = {
            let mut list = lock(&self.entries);
            let result = action(&mut list);
            // Une ligne posee avec son propre identifiant (playlist rechargee, copie du serveur au poste) fait avancer le compteur : une ligne ajoutee ensuite ne reprend
            // jamais un identifiant deja pris. En C#, l'appelant devait y penser, et le studio local l'oubliait.
            if let Some(highest) = list.iter().map(EntryRef::id).max() {
                self.last_id.fetch_max(highest, Ordering::Relaxed);
            }
            self.version.fetch_add(1, Ordering::AcqRel);
            result
        };
        self.changed.raise(&());
        result
    }

    /// Annonce une modification faite par [`with`](Self::with) : version et evenement, hors verrou (`Mutate(_ => { })` en C#).
    pub fn touch(&self) {
        self.mutate(|_| {});
    }

    /// Prochain identifiant de ligne, toujours au-dela de ceux de la liste.
    pub fn new_id(&self) -> i64 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn append(&self, entry: impl Into<EntryRef>) -> EntryRef {
        self.insert(usize::MAX, entry)
    }

    /// Ajoute plusieurs elements en fin de playlist en une seule modification (un seul evenement `changed`, une seule ecriture).
    pub fn append_range(&self, entries: impl IntoIterator<Item = impl Into<EntryRef>>) -> Vec<EntryRef> {
        let added: Vec<EntryRef> = entries.into_iter().map(|e| self.with_id(e)).collect();
        self.mutate(|list| list.extend(added.iter().cloned()));
        added
    }

    /// L'index est ramene dans la liste : `usize::MAX` ajoute a la fin.
    pub fn insert(&self, index: usize, entry: impl Into<EntryRef>) -> EntryRef {
        let e = self.with_id(entry);
        self.mutate(|list| list.insert(index.min(list.len()), e.clone()));
        e
    }

    /// Insere a l'index choisi sous le verrou (complement ADR-0008 du 2026-11-15, gardes de l'insertion) : `place` voit la liste telle qu'elle est a cet instant et
    /// rend l'index d'insertion, ou `None` pour ne rien inserer. Aucune autre modification ne s'intercale entre le choix et l'insertion. Retourne la ligne inseree
    /// (identifiant attribue), ou `None`.
    pub fn insert_at(&self, entry: impl Into<EntryRef>, place: impl FnOnce(&[EntryRef]) -> Option<usize>) -> Option<EntryRef> {
        let inserted = self.with(|list| {
            let index = place(list)?;
            let e = self.with_id(entry);
            list.insert(index.min(list.len()), e.clone());
            Some(e)
        })?;
        self.touch();
        Some(inserted)
    }

    /// Insere juste avant une ligne encore en attente (bouche-trou avant une heure fixe). `None` si l'ancre est inconnue ou deja partie.
    pub fn insert_before(&self, anchor_id: i64, entry: impl Into<EntryRef>) -> Option<EntryRef> {
        self.insert_at(entry, |list| index_of(list, anchor_id).filter(|i| list[*i].is_pending()))
    }

    /// Insere les lignes d'une heure de log a sa place (complement ADR-0011 du 2026-09-27), en une seule modification : avant la premiere ligne en attente prevue
    /// plus tard (heure de log posterieure, ou heure imposee hors log a partir de la fin de l'heure), sinon en fin de liste ; jamais avant la zone en attente. Les
    /// lignes deja la sans heure prevue (insertions a la main, secours) restent devant : elles etaient la pour passer avant. Une ligne hors log a heure imposee dans
    /// l'heure (evenement insere en avance) est rangee parmi les lignes de l'heure selon son heure. Idempotent : une heure deja presente (meme `log_hour_utc`, jouee
    /// ou non) n'est pas reinseree et la liste retournee est vide. Retourne les lignes ajoutees, dans l'ordre du log.
    pub fn insert_hour(&self, hour_start_utc: DateTime, entries: impl IntoIterator<Item = impl Into<EntryRef>>) -> Vec<EntryRef> {
        let mut entries = entries.into_iter().peekable();
        let hour = Some(hour_start_utc);
        let added = self.with(|list| {
            if entries.peek().is_none() || list.iter().any(|e| e.log_hour_utc() == hour) {
                return Vec::new();
            }
            let hour_end = hour_start_utc + TimeDelta::hours(1);
            let added = self.log_entries(hour_start_utc, entries);
            let first = first_pending(list).unwrap_or(list.len());
            let is_intruder = |e: &EntryRef| {
                e.with(|e| {
                    e.is_pending()
                        && e.log_hour_utc.is_none()
                        && e.timing != EntryTiming::Normal
                        && e.fixed_time_utc.is_some_and(|f| f >= hour_start_utc && f < hour_end)
                })
            };
            let mut intruders: Vec<EntryRef> = list.extract_if(first.., |e| is_intruder(e)).collect();
            intruders.sort_by_key(EntryRef::fixed_time_utc);
            let mut block = added.clone();
            for x in intruders {
                let at = x.fixed_time_utc();
                let later = |b: &EntryRef| {
                    b.with(|b| b.log_hour_utc == hour && b.scheduled_at_utc.or(b.fixed_time_utc).is_none_or(|t| Some(t) > at))
                };
                let k = block.iter().position(later).unwrap_or(block.len());
                block.insert(k, x);
            }
            let at = (first..list.len())
                .find(|i| list[*i].with(|e| e.is_pending() && is_planned_after(e, hour_start_utc, hour_end)))
                .unwrap_or(list.len());
            list.splice(at..at, block);
            added
        });
        if !added.is_empty() {
            self.touch();
        }
        added
    }

    /// Met les lignes d'une heure de log en suivant, devant tout ce qui reste a venir, en une seule modification (« Charger une heure » du poste, complement ADR-0011
    /// du 2026-11-04). Les lignes deja terminees de cette heure (jouees, expirees) peuvent etre la ; si une de ses lignes est encore a venir, rien n'est insere et la
    /// liste retournee est vide. Les lignes donnees terminees (expirees) passent devant.
    pub fn insert_hour_next(&self, hour_start_utc: DateTime, entries: impl IntoIterator<Item = impl Into<EntryRef>>) -> Vec<EntryRef> {
        let mut entries = entries.into_iter().peekable();
        let added = self.with(|list| {
            if entries.peek().is_none() || list.iter().any(|e| e.log_hour_utc() == Some(hour_start_utc) && e.is_pending()) {
                return Vec::new();
            }
            let added = self.log_entries(hour_start_utc, entries);
            let first = first_pending(list).unwrap_or(list.len());
            list.splice(first..first, added.iter().cloned());
            added
        });
        if !added.is_empty() {
            self.touch();
        }
        added
    }

    fn log_entries(&self, hour_start_utc: DateTime, entries: impl Iterator<Item = impl Into<EntryRef>>) -> Vec<EntryRef> {
        entries
            .map(|entry| {
                let e = self.with_id(entry);
                e.update(|e| {
                    e.log_hour_utc = Some(hour_start_utc);
                    e.origin = EntryOrigin::Log;
                });
                e
            })
            .collect()
    }

    /// Une ligne sans identifiant est copiee avec le suivant, l'original reste tel quel ; une ligne qui en a un est la meme ligne.
    fn with_id(&self, entry: impl Into<EntryRef>) -> EntryRef {
        let entry = entry.into();
        if entry.id() != 0 {
            return entry;
        }
        EntryRef::new(PlaylistEntry {
            id: self.new_id(),
            ..entry.snapshot()
        })
    }

    pub fn remove(&self, id: i64) -> bool {
        self.bump_if(|list| remove_all(list, |e| e.id() == id && e.is_pending()) > 0)
    }

    pub fn move_to(&self, id: i64, new_index: usize) -> bool {
        self.bump_if(|list| {
            let Some(i) = index_of(list, id).filter(|i| list[*i].is_pending()) else {
                return false;
            };
            let e = list.remove(i);
            let first = first_pending(list).unwrap_or(list.len());
            list.insert(new_index.clamp(first, list.len()), e);
            true
        })
    }

    /// Recycle un element deja joue (ou saute, ou en erreur) : une copie en attente est placee en suivant, juste apres l'element en cours. L'original garde son
    /// historique. Retourne la nouvelle ligne, ou `None` si l'element est introuvable ou encore en attente. Sans garde : le geste d'un operateur passe par
    /// [`recycled_copy_of`](Self::recycled_copy_of) puis [`playlist_edit_rules::apply_insert`](crate::playlist_edit_rules::apply_insert) (complement ADR-0008 du
    /// 2026-11-15).
    pub fn recycle(&self, id: i64) -> Option<EntryRef> {
        let copy = self.recycled_copy_of(id)?;
        let first = self.with(|list| first_pending(list));
        Some(self.insert(first.unwrap_or(usize::MAX), copy))
    }

    /// Copie en attente d'un element deja joue (ou saute, ou en erreur), pas encore inseree : l'operateur l'insere en suivant par les gardes du direct. `None` si
    /// l'element est introuvable, encore en attente ou a l'antenne.
    pub fn recycled_copy_of(&self, id: i64) -> Option<PlaylistEntry> {
        let source = self.with(|list| {
            list.iter()
                .find(|e| e.id() == id && !e.is_pending() && e.status() != EntryStatus::Playing)
                .map(EntryRef::snapshot)
        })?;
        Some(PlaylistEntry {
            media_item_id: source.media_item_id,
            kind: source.kind,
            title: source.title,
            artist: source.artist,
            file_path: source.file_path,
            duration_ms: source.duration_ms,
            cues: source.cues,
            fade_out_ms: source.fade_out_ms,
            note: Some(match source.note.as_deref() {
                None | Some("") => "recyclé".to_owned(),
                Some(note) => format!("{note} · recyclé"),
            }),
            origin: EntryOrigin::Manual, // geste de l'animateur : passe apres l'heure fixe s'il n'a pas eu le temps de partir
            // La voix posee pendant l'element ne suit pas : elle etait propre a cette diffusion (« il est 15 h… »). Le reglage de baisse d'un VT, si.
            duck: source.duck,
            ..PlaylistEntry::default()
        })
    }

    /// Remplace les marqueurs d'une ligne encore a jouer ou en cours (editeur de mix). Faux si la ligne est inconnue ou terminee.
    pub fn update_cues(&self, id: i64, cues: &CuePointsDto, fade_out_ms: Option<i32>) -> bool {
        self.edit_unfinished(id, |e| {
            e.cues = cues.clone();
            if let Some(f) = fade_out_ms {
                e.fade_out_ms = f;
            }
            true
        })
    }

    /// Pose, remplace ou retire (`None`) la voix posee pendant une ligne encore a jouer ou en cours. Faux si la ligne est inconnue, terminee, ou ne peut pas porter
    /// de voix (commande, voice track). L'automation re-arme la voix du player qui tient la ligne
    /// ([`AutomationEngine::update_overlay`](crate::AutomationEngine::update_overlay)).
    pub fn set_overlay(&self, id: i64, overlay: Option<&VoiceOverlayDto>) -> bool {
        self.edit_unfinished(id, |e| {
            if overlay.is_some() && !voice_overlay_rules::can_host(e.kind, Some(&e.file_path)) {
                return false;
            }
            e.overlay = overlay.map(voice_overlay_rules::normalize);
            true
        })
    }

    fn edit_unfinished(&self, id: i64, edit: impl FnOnce(&mut PlaylistEntry) -> bool) -> bool {
        self.bump_if(|list| index_of(list, id).is_some_and(|i| list[i].update(|e| !e.is_done() && edit(e))))
    }

    /// Place l'element juste apres l'element en cours (play next).
    pub fn make_next(&self, id: i64) -> bool {
        self.move_to(id, 0)
    }

    /// Vide la partie a venir : seuls les elements en attente (Queued / Loaded) partent ; l'historique et la ligne a l'antenne restent.
    pub fn clear(&self) {
        self.mutate(|list| list.retain(|e| !e.is_pending()));
    }

    /// Alias explicite de [`clear`](Self::clear) : retire toutes les lignes en attente, retourne le nombre retire.
    pub fn clear_pending(&self) -> usize {
        self.remove_pending(|_| true)
    }

    /// Retire les lignes en attente qui satisfont le predicat (heure remplacee par « Charger une heure ») ; retourne le nombre retire.
    pub fn remove_pending(&self, predicate: impl Fn(&EntryRef) -> bool) -> usize {
        self.remove_where(|e| e.is_pending() && predicate(e))
    }

    /// Retire les lignes terminees (jouees, sautees, en erreur) qui satisfont le predicat. Jamais une ligne a l'antenne ni une ligne en attente : la retention et
    /// « Retirer les elements joues » ne touchent qu'a l'historique affiche. Version incrementee seulement si quelque chose part. Retourne le nombre de lignes
    /// retirees.
    pub fn remove_played(&self, predicate: impl Fn(&EntryRef) -> bool) -> usize {
        self.remove_where(|e| e.is_done() && predicate(e))
    }

    fn remove_where(&self, predicate: impl Fn(&EntryRef) -> bool) -> usize {
        let n = self.with(|list| remove_all(list, predicate));
        if n > 0 {
            self.touch();
        }
        n
    }

    fn bump_if(&self, edit: impl FnOnce(&mut Vec<EntryRef>) -> bool) -> bool {
        let changed = self.with(edit);
        if changed {
            self.touch();
        }
        changed
    }
}

/// Ligne prevue apres l'heure donnee : d'une heure de log posterieure, ou hors log a une heure imposee a partir de la fin de l'heure.
fn is_planned_after(e: &PlaylistEntry, hour_start_utc: DateTime, hour_end_utc: DateTime) -> bool {
    match e.log_hour_utc {
        Some(hour) => hour > hour_start_utc,
        None => e.timing != EntryTiming::Normal && e.fixed_time_utc.is_some_and(|f| f >= hour_end_utc),
    }
}
