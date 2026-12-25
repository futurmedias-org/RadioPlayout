//! Reglages, evenements et etat publics du moteur d'automation.

use std::sync::Arc;

use radio_audio::rendering::HookRenderer;
use radio_audio::{MixBus, TimeSpan};
use radio_contracts::text::{len, truncate};
use radio_contracts::{AsRunDto, DateTime, ItemKind, TimeZone, VoiceOverlayDto, voice_track_conventions};

use crate::actions::ActionFailure;
use crate::playlist_model::{BacktimingConflict, PlaylistEntry, PlayoutMode};

/// Executeur des lignes « Commande » (texte d'actions, ADR-0030). Appele sur un thread a part : il peut bloquer (`Handle::block_on` pour un moteur d'actions tokio). Une erreur
/// devient un incident « commande ».
pub type CommandRunner = Arc<dyn Fn(&str) -> Result<(), ActionFailure> + Send + Sync>;

/// Source des bouche-trous (complement ADR-0011 des 2026-09-27 et 2026-09-29) : recoit le trou prevu avant l'heure fixe et rend les elements a enchainer pour le couvrir (le
/// dernier sera coupe en fondu par l'heure fixe), ou `None`. Appelee sur un thread a part : elle peut bloquer. Si la suite rendue ne couvre pas le trou, le moteur redemande quand le
/// reste approche (huit demandes au plus par heure fixe). Cote serveur : categories de comblage, musique de l'heure, secours.
pub type GapFiller = Arc<dyn Fn(&GapFillRequest) -> Result<Option<GapFill>, ActionFailure> + Send + Sync>;

#[derive(Clone)]
pub struct AutomationOptions {
    pub player_count: usize,
    /// Bus par player (index = numero de player, cyclique) : un poste peut sortir le player A et le player B sur deux cartes son. Vide = tous sur le bus du moteur.
    pub player_buses: Vec<Arc<MixBus>>,
    pub hard_fade: TimeSpan,
    pub poll: TimeSpan,
    pub hard_times_fire_in_assist: bool,
    pub check_files_exist: bool,
    /// Rendu des elements « extraits à venir » (ADR-0029) ; `None` = ces elements sont sautes avec un incident.
    pub hook_renderer: Option<Arc<dyn HookRenderer>>,
    pub hook_crossfade_ms: i32,
    /// Avance du prechargement d'une heure fixe dans un player : elle part a l'heure exacte, sans temps d'ouverture du fichier.
    pub hard_preload: TimeSpan,
    /// Trou minimal avant une heure fixe pour lancer un bouche-trou ; en dessous, le silence court est accepte.
    pub gap_fill_min: TimeSpan,
    /// Fuseau des heures ecrites dans les notes, les incidents et les conflits (heure locale de la station).
    pub time_zone: TimeZone,
    /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : temps qu'il doit rester avant le segue de la ligne interrompue (et avant la prochaine heure fixe) pour
    /// qu'elle reprenne ; en dessous, la suite part comme avant.
    pub restart_minimum: TimeSpan,
    /// Fondu d'entree de la ligne reprise apres redemarrage : jamais un depart sec au milieu d'une onde.
    pub restart_fade: TimeSpan,
}

impl Default for AutomationOptions {
    fn default() -> Self {
        AutomationOptions {
            player_count: 3,
            player_buses: Vec::new(),
            hard_fade: TimeSpan::from_millis(1500),
            poll: TimeSpan::from_millis(20),
            hard_times_fire_in_assist: true,
            check_files_exist: true,
            hook_renderer: None,
            hook_crossfade_ms: 1000,
            hard_preload: TimeSpan::from_secs(30),
            gap_fill_min: TimeSpan::from_secs(3),
            time_zone: TimeZone::UTC,
            restart_minimum: TimeSpan::from_secs(3),
            restart_fade: TimeSpan::from_millis(300),
        }
    }
}

/// `Started` / `Ended` / `Cut` / `Skipped` : vie normale d'une ligne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryEventKind {
    Started,
    Ended,
    Cut,
    Skipped,
    /// Complement ADR-0008 du 2026-10-03 : la ligne etait a l'antenne quand le processus precedent s'est arrete et n'a pas repris au redemarrage ; leve une fois, a la reprise,
    /// pour l'as-run seulement (jamais un declencheur « fin d'element » : ce serait un rejeu tardif, ADR-0012).
    Interrupted,
}

/// Evenement de ligne.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryEvent {
    pub kind: EntryEventKind,
    pub entry: PlaylistEntry,
    pub at_utc: DateTime,
    /// Audio reellement diffuse (pour une ligne reprise apres redemarrage, sans le trou de l'arret).
    pub played: TimeSpan,
    /// Note d'as-run posee par le moteur (« repris après redémarrage (arrêt de 6 s) », « interrompu (redémarrage) »).
    pub note: Option<String>,
}

/// Voix posee pendant une ligne (complement ADR-0014 du 2026-10-01) : depart (Started), fin (Ended) ou coupure (Cut), pour l'as-run. Jamais leve pour une voix qui n'est pas
/// partie. Separe de [`EntryEvent`] : la voix ne change ni le titre a l'antenne (now-playing, encodeurs), ni les declencheurs « debut d'element ».
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayEvent {
    pub kind: EntryEventKind,
    /// Copie de la ligne hote.
    pub host: PlaylistEntry,
    pub overlay: VoiceOverlayDto,
    pub at_utc: DateTime,
    pub started_at_utc: Option<DateTime>,
    pub played: TimeSpan,
}

impl OverlayEvent {
    /// Ligne d'as-run de la voix (serveur et poste) : Kind Voicetrack, le voice track en `media_item_id`, rattachee a la ligne hote (`playlist_entry_id`), note
    /// « voix pendant « X » » (« · coupée » si coupee), cle distincte de celle de l'hote.
    pub fn to_as_run(&self, holder_id: &str, source: &str, holder_name: &str) -> AsRunDto {
        let started = self.started_at_utc.unwrap_or(self.at_utc);
        let cut = if self.kind == EntryEventKind::Cut { " · coupée" } else { "" };
        let mut note = format!("voix pendant « {} »{cut}", self.host.title);
        if len(&note) > 256 {
            note = truncate(&note, 256).to_owned();
        }
        AsRunDto {
            client_key: format!("{holder_id}:{}:voix:{}", self.host.id, started.ticks()),
            media_item_id: self.overlay.media_item_id,
            playlist_entry_id: Some(self.host.id),
            kind: ItemKind::Voicetrack,
            title: self.overlay.title.clone(),
            artist: voice_track_conventions::ARTIST.to_owned(),
            started_at_utc: started,
            ended_at_utc: Some(self.at_utc),
            played_ms: self.played.total_milliseconds() as i32,
            source: source.to_owned(),
            holder_name: holder_name.to_owned(),
            note: Some(note),
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationIncident {
    pub at_utc: DateTime,
    pub kind: String,
    pub message: String,
    pub entry_id: Option<i64>,
}

/// Demande de bouche-trou : duree du trou prevu, son debut et l'heure fixe qu'il precede (UTC).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GapFillRequest {
    pub gap: TimeSpan,
    pub gap_start_utc: DateTime,
    pub hard_time_utc: DateTime,
}

/// Reponse a une demande de bouche-trou (complement ADR-0011 du 2026-09-29) : elements a enchainer dans l'ordre juste avant l'heure fixe (le dernier est coupe en fondu par elle)
/// et la source dite au journal (« catégorie COMBLAGES »). Si la suite ne couvre pas tout le trou, le moteur en redemande quand le reste approche.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GapFill {
    pub entries: Vec<PlaylistEntry>,
    pub source: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AutomationSnapshot {
    pub mode: PlayoutMode,
    pub is_running: bool,
    pub current: Option<PlaylistEntry>,
    pub current_remaining: TimeSpan,
    pub current_position: TimeSpan,
    pub next: Option<PlaylistEntry>,
    pub entries: Vec<PlaylistEntry>,
    pub conflicts: Vec<BacktimingConflict>,
    pub offset_from_schedule: TimeSpan,
    /// Ligne tenue par chaque player ; `None` avant `start`.
    pub slot_entries: Option<Vec<Option<i64>>>,
}
