//! Qui recoit les commandes d'antenne de la fenetre : le serveur, ou le moteur du poste en studio local.

use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    sync::Arc,
};

use async_trait::async_trait;
use radio_automation::{
    AutomationEngine, EntryOrigin, PlaylistEntry, auto_transport_lock,
    playlist_edit_rules::{self, PlaylistEdit},
};
use radio_client_core::{Error, api::http_station_link::HttpStationLink, client_session::ClientSession};
use radio_contracts::{
    AirCommandDto, CuePointsDto, DateTime, DateTimeKind, InsertPosition, PlaylistEntryDto, StationStateDto, VoiceOverlayDto,
    permission_catalog,
};

use crate::{
    abstractions::{Answer, LocalEvent, Worker, background},
    services::answered,
    view_models::PlayoutMode,
};

/// Reponse a une commande : `None` si elle est acceptee, sinon la phrase a afficher.
pub type Refusal = Answer<Option<String>>;

fn refused(why: &str) -> Refusal {
    answered(Some(why.to_owned()))
}

/// Destinataire des commandes d'antenne quand le poste est relie a un serveur. En son absence (demonstration), `MainViewModel` simule l'enchainement.
///
/// La commande part a l'appel, pas quand sa reponse est attendue : deux gestes rapproches gardent leur ordre.
pub trait AirController {
    fn play_next(&self) -> Refusal;
    fn fade(&self) -> Refusal;
    fn stop(&self) -> Refusal;

    /// STOP d'un deck : cette ligne seulement.
    fn stop_entry(&self, _entry_id: i64) -> Refusal {
        self.stop()
    }

    /// FADE d'un deck : cette ligne seulement.
    fn fade_entry(&self, _entry_id: i64) -> Refusal {
        self.fade()
    }

    fn set_mode(&self, mode: PlayoutMode) -> Refusal;
    fn make_next(&self, entry_id: i64) -> Refusal;

    /// Deplace une ligne encore en attente a l'index donne de la playlist (le moteur borne a la zone en attente).
    fn move_to(&self, entry_id: i64, new_index: i32) -> Refusal;

    /// Place l'element en suivant et enchaine tout de suite (bouton ON de la playlist).
    fn play_now(&self, entry_id: i64) -> Refusal;

    /// Remet un element deja joue en attente juste apres l'element courant.
    fn recycle(&self, entry_id: i64) -> Refusal;
    fn remove(&self, entry_id: i64) -> Refusal;

    /// Insere un element de la mediatheque en suivant ou en fin de playlist.
    fn insert(&self, media_item_id: i64, at_end: bool) -> Refusal;

    /// Insertion a une position precise ; par defaut, en suivant.
    fn insert_at(&self, media_item_id: i64, _index: i32) -> Refusal {
        self.insert(media_item_id, false)
    }

    /// Pause de l'antenne (players figes).
    fn pause(&self) -> Refusal;
    fn unpause(&self) -> Refusal;

    /// Vrai quand le fader de deck agit (studio local) ; en telecommande le fader est masque.
    fn can_set_gain(&self) -> bool;
    fn set_gain(&self, entry_id: i64, gain_db: f64) -> Refusal;

    /// Marqueurs revises d'une ligne : segue, fondus, cue-in/out de la ligne, pas du titre.
    fn set_cues(&self, entry_id: i64, cues: CuePointsDto) -> Refusal;

    /// Retire les lignes deja passees ; la ligne a l'antenne et ce qui reste a venir restent.
    fn clear_played(&self) -> Refusal {
        refused("Nettoyage de la playlist indisponible sur ce poste.")
    }

    /// Charger des maintenant la prochaine heure planifiee.
    fn load_next_hour(&self) -> Refusal {
        refused("Chargement d'heure indisponible sur ce poste.")
    }

    /// L'heure de log choisie en suivant, calee sur l'heure (lignes passees « expirées ») ou entiere.
    fn load_hour(&self, _hour_start_utc: DateTime, _at_current_time: bool) -> Refusal {
        refused("Chargement d'heure indisponible sur ce poste.")
    }

    /// Retire les lignes a venir d'une heure de log ; l'heure ne revient pas d'elle-meme.
    fn remove_hour(&self, _hour_start_utc: DateTime) -> Refusal {
        refused("Retirer une heure est indisponible sur ce poste.")
    }

    /// Vide tout ce qui reste a venir ; l'element en cours va jusqu'au bout.
    fn clear_pending(&self) -> Refusal {
        refused("Vider la playlist est indisponible sur ce poste.")
    }

    /// Pose, deplace ou retire (`None`) la voix posee pendant une ligne. `local_file` : le fichier de la voix lisible sur ce poste.
    fn set_overlay(&self, _entry_id: i64, _overlay: Option<VoiceOverlayDto>, _local_file: Option<String>) -> Refusal {
        refused("Voix posée indisponible sur ce poste.")
    }

    /// Avis de la derniere commande acceptee : une insertion recalee le dit (« placé après l'écran « … » : un écran ne se coupe pas »).
    fn last_notice(&self) -> Option<String> {
        None
    }

    /// Index reel de la ligne posee par la derniere insertion acceptee, dans la playlist de celui qui tient l'antenne ; `None` s'il n'est pas connu.
    fn last_inserted_index(&self) -> Option<i32> {
        None
    }
}

/// Ce qu'une insertion ou une commande a laisse a dire.
#[derive(Debug, Default)]
struct Outcome {
    notice: RefCell<Option<String>>,
    inserted: Cell<Option<i32>>,
}

/// Telecommande : les commandes partent au serveur par l'API ; le serveur repond avec son etat.
#[derive(Debug)]
pub struct RemoteAirController {
    link: Arc<HttpStationLink>,
    /// Etat renvoye avec la derniere reponse (la liaison l'applique sans attendre le WebSocket).
    pub state_returned: Rc<LocalEvent<StationStateDto>>,
    last: Rc<Outcome>,
}

impl RemoteAirController {
    pub fn new(link: Arc<HttpStationLink>) -> Rc<Self> {
        Rc::new(Self {
            link,
            state_returned: Rc::default(),
            last: Rc::default(),
        })
    }

    /// La ligne posee : celle de cet element portant le plus grand identifiant (le serveur les attribue en croissant).
    pub fn inserted_index(playlist: &[PlaylistEntryDto], media_item_id: Option<i64>) -> Option<i32> {
        let media = Some(media_item_id?);
        let posed = playlist.iter().enumerate().filter(|(_, e)| e.media_item_id == media);
        // A identifiants egaux, la premiere.
        posed.max_by(|(i, a), (j, b)| a.id.cmp(&b.id).then(j.cmp(i))).map(|(i, _)| i as i32)
    }

    fn send(&self, kind: &str, fill: impl FnOnce(&mut AirCommandDto)) -> Refusal {
        let mut command = AirCommandDto {
            kind: kind.to_owned(),
            ..AirCommandDto::default()
        };
        fill(&mut command);
        let is_insert = kind == "Insert";
        if is_insert {
            self.last.inserted.set(None);
        }
        let media = command.media_item_id;
        let link = self.link.clone();
        // Part tout de suite, meme si la reponse n'est pas encore attendue.
        let call = radio_client_core::spawn(async move { link.command(&command).await });
        let (last, state_returned) = (self.last.clone(), self.state_returned.clone());
        Box::pin(async move {
            let result = match call.join().await {
                Some(Ok(result)) => result,
                Some(Err(error)) => return Some(explain(&error)),
                None => return Some("Serveur injoignable : commande interrompue".to_owned()),
            };
            if let Some(state) = &result.state {
                state_returned.raise(state);
            }
            last.notice.replace(result.message.clone().filter(|_| result.accepted));
            if !result.accepted {
                return Some(result.message.unwrap_or_else(|| "Commande refusée par le serveur.".to_owned()));
            }
            if let Some(state) = result.state.filter(|_| is_insert) {
                last.inserted.set(Self::inserted_index(&state.playlist, media));
            }
            None
        })
    }

    fn on_entry(&self, kind: &str, entry_id: i64) -> Refusal {
        self.send(kind, |c| c.entry_id = Some(entry_id))
    }
}

fn explain(error: &Error) -> String {
    match error.api() {
        Some(refused) if refused.status == 403 => match refused.error.as_ref().and_then(|e| e.permission.as_deref()) {
            Some(missing) => format!(
                "Votre compte n'a pas le droit « {} » sur cette station.",
                permission_catalog::label_of(missing)
            ),
            None => "Votre compte n'a pas le droit de piloter l'antenne.".to_owned(),
        },
        _ => format!("Serveur injoignable : {error}"),
    }
}

impl AirController for RemoteAirController {
    fn play_next(&self) -> Refusal {
        self.send("PlayNext", |_| {})
    }

    fn fade(&self) -> Refusal {
        self.send("Fade", |_| {})
    }

    fn stop(&self) -> Refusal {
        self.send("Stop", |_| {})
    }

    fn stop_entry(&self, entry_id: i64) -> Refusal {
        self.on_entry("StopEntry", entry_id)
    }

    fn fade_entry(&self, entry_id: i64) -> Refusal {
        self.on_entry("FadeEntry", entry_id)
    }

    fn set_mode(&self, mode: PlayoutMode) -> Refusal {
        self.send("SetMode", |c| c.mode = Some(mode as i32))
    }

    fn make_next(&self, entry_id: i64) -> Refusal {
        self.on_entry("MakeNext", entry_id)
    }

    fn move_to(&self, entry_id: i64, new_index: i32) -> Refusal {
        self.send("Move", |c| {
            c.entry_id = Some(entry_id);
            c.index = Some(new_index);
        })
    }

    fn play_now(&self, entry_id: i64) -> Refusal {
        self.on_entry("PlayNow", entry_id)
    }

    fn recycle(&self, entry_id: i64) -> Refusal {
        self.on_entry("Recycle", entry_id)
    }

    fn remove(&self, entry_id: i64) -> Refusal {
        self.on_entry("Remove", entry_id)
    }

    fn insert(&self, media_item_id: i64, at_end: bool) -> Refusal {
        self.send("Insert", |c| {
            c.media_item_id = Some(media_item_id);
            c.position = Some(if at_end { InsertPosition::End } else { InsertPosition::Next }.value());
        })
    }

    fn insert_at(&self, media_item_id: i64, index: i32) -> Refusal {
        self.send("Insert", |c| {
            c.media_item_id = Some(media_item_id);
            c.index = Some(index);
            c.position = Some(InsertPosition::Next.value());
        })
    }

    fn pause(&self) -> Refusal {
        self.send("Pause", |_| {})
    }

    fn unpause(&self) -> Refusal {
        self.send("Unpause", |_| {})
    }

    fn can_set_gain(&self) -> bool {
        false
    }

    fn set_gain(&self, _entry_id: i64, _gain_db: f64) -> Refusal {
        refused("Le fader de deck n'agit qu'en studio local.")
    }

    fn set_cues(&self, entry_id: i64, cues: CuePointsDto) -> Refusal {
        self.send("SetCues", |c| {
            c.entry_id = Some(entry_id);
            c.cues = Some(cues);
        })
    }

    fn clear_played(&self) -> Refusal {
        self.send("ClearPlayed", |_| {})
    }

    fn load_next_hour(&self) -> Refusal {
        self.send("LoadNextHour", |_| {})
    }

    fn load_hour(&self, hour_start_utc: DateTime, at_current_time: bool) -> Refusal {
        self.send("LoadHour", |c| {
            c.hour_utc = Some(hour_start_utc.with_kind(DateTimeKind::Utc));
            c.at_current_time = Some(at_current_time);
        })
    }

    fn remove_hour(&self, hour_start_utc: DateTime) -> Refusal {
        self.send("RemoveHour", |c| c.hour_utc = Some(hour_start_utc.with_kind(DateTimeKind::Utc)))
    }

    fn clear_pending(&self) -> Refusal {
        self.send("ClearPending", |_| {})
    }

    fn set_overlay(&self, entry_id: i64, overlay: Option<VoiceOverlayDto>, _local_file: Option<String>) -> Refusal {
        let kind = if overlay.is_some() { "SetOverlay" } else { "ClearOverlay" };
        self.send(kind, |c| {
            c.entry_id = Some(entry_id);
            c.overlay = overlay;
        })
    }

    fn last_notice(&self) -> Option<String> {
        self.last.notice.borrow().clone()
    }

    fn last_inserted_index(&self) -> Option<i32> {
        self.last.inserted.get()
    }
}

/// Fabrique une ligne de playlist a partir d'un element de la mediatheque (fiche et chemin local) ; `None` : introuvable ou illisible.
#[async_trait]
pub trait EntryFactory: Send + Sync {
    async fn entry(&self, media_item_id: i64) -> radio_client_core::Result<Option<PlaylistEntry>>;
}

/// Studio local : les commandes vont au moteur d'automation du poste. Son verrou peut attendre un fichier : elles se font sur un fil a part, dans leur ordre.
pub struct LocalAirController {
    session: Arc<ClientSession>,
    orders: Worker,
    entries: RefCell<Option<Arc<dyn EntryFactory>>>,
    last: Rc<Outcome>,
}

const NOT_HELD: &str = "Ce poste ne tient pas l'antenne.";
const NOT_PENDING: &str = "Cet élément n'est plus en attente.";

impl LocalAirController {
    pub fn new(session: Arc<ClientSession>) -> Rc<Self> {
        Rc::new(Self {
            session,
            orders: Worker::new("antenne"),
            entries: RefCell::default(),
            last: Rc::default(),
        })
    }

    pub fn set_entry_factory(&self, entries: Arc<dyn EntryFactory>) {
        self.entries.replace(Some(entries));
    }

    fn engine(&self) -> Option<Arc<AutomationEngine>> {
        self.session.holds_air().then(|| self.session.local_engine()).flatten()
    }

    fn order(&self, order: impl FnOnce(&AutomationEngine) -> Option<String> + Send + 'static) -> Refusal {
        let Some(engine) = self.engine() else { return refused(NOT_HELD) };
        let done = self.orders.run(move || order(&engine));
        Box::pin(async move { done.await.unwrap_or_else(|| Some("Commande interrompue.".to_owned())) })
    }

    /// Un geste de transport, refuse en AUTO comme par le serveur. L'automation du moteur local n'est pas bloquee.
    fn transport(&self, kind: &'static str, order: impl FnOnce(&AutomationEngine) -> Option<String> + Send + 'static) -> Refusal {
        self.order(move |engine| {
            if auto_transport_lock::blocks(engine.mode(), Some(kind)) {
                return Some(auto_transport_lock::REFUSAL.to_owned());
            }
            order(engine)
        })
    }

    /// Juge et applique sous le verrou de la playlist du moteur : la meme regle que le serveur.
    fn edit(&self, entry_id: i64, edit: PlaylistEdit, to_index: i32) -> Refusal {
        self.order(move |engine| {
            let verdict = playlist_edit_rules::apply(engine.playlist(), entry_id, edit, &engine.edit_context(), to_index);
            verdict.refusal.map(|why| {
                if why == playlist_edit_rules::GONE {
                    NOT_PENDING.to_owned()
                } else {
                    why
                }
            })
        })
    }

    /// `index` : `None` en suivant, `i32::MAX` en fin. Jamais devant ce qui part ni au milieu d'un ecran : l'index est recale, jamais refuse.
    fn insert_media(&self, media_item_id: i64, index: Option<i32>) -> Refusal {
        self.last.inserted.set(None);
        let Some(engine) = self.engine() else { return refused(NOT_HELD) };
        let Some(entries) = self.entries.borrow().clone() else {
            return refused("Insertion locale indisponible sur ce poste.");
        };
        let (orders, last) = (self.orders.clone(), self.last.clone());
        Box::pin(async move {
            let mut entry = match background(async move { entries.entry(media_item_id).await }).await {
                Ok(Some(entry)) => entry,
                Ok(None) => {
                    return Some(format!(
                        "Élément #{media_item_id} introuvable ou fichier illisible depuis ce poste."
                    ));
                }
                Err(error) => return Some(format!("Commande impossible : {error}")),
            };
            // A la main : passe apres l'heure fixe si elle n'a pas eu le temps de partir.
            entry.origin = EntryOrigin::Manual;
            let order = move || {
                let place = |list: &[radio_automation::EntryRef]| {
                    let first_pending = || list.iter().position(|e| e.is_pending()).unwrap_or(list.len()) as i32;
                    index.map_or_else(first_pending, |index| index.min(list.len() as i32))
                };
                playlist_edit_rules::apply_insert(engine.playlist(), entry, place, &engine.edit_context()).0
            };
            let Some(verdict) = orders.run(order).await else {
                return Some("Commande interrompue.".to_owned());
            };
            last.notice.replace(verdict.moved);
            last.inserted.set(Some(verdict.index));
            None
        })
    }
}

impl AirController for LocalAirController {
    fn play_next(&self) -> Refusal {
        self.transport("PlayNext", |engine| {
            engine.play_next();
            None
        })
    }

    fn fade(&self) -> Refusal {
        self.transport("Fade", |engine| {
            engine.fade_current(None);
            None
        })
    }

    fn stop(&self) -> Refusal {
        self.transport("Stop", |engine| {
            engine.stop_all();
            None
        })
    }

    fn stop_entry(&self, entry_id: i64) -> Refusal {
        self.transport("StopEntry", move |engine| {
            engine.stop_entry(entry_id);
            None
        })
    }

    fn fade_entry(&self, entry_id: i64) -> Refusal {
        self.transport("FadeEntry", move |engine| {
            engine.fade_entry(entry_id, None);
            None
        })
    }

    fn set_mode(&self, mode: PlayoutMode) -> Refusal {
        self.order(move |engine| {
            engine.set_mode(mode.into());
            None
        })
    }

    fn make_next(&self, entry_id: i64) -> Refusal {
        self.edit(entry_id, PlaylistEdit::MakeNext, 0)
    }

    fn move_to(&self, entry_id: i64, new_index: i32) -> Refusal {
        self.edit(entry_id, PlaylistEdit::Move, new_index)
    }

    fn play_now(&self, entry_id: i64) -> Refusal {
        self.transport("PlayNow", move |engine| {
            if !engine.playlist().make_next(entry_id) {
                return Some(NOT_PENDING.to_owned());
            }
            engine.play_next();
            None
        })
    }

    /// Inserer une copie au premier rang a venir : memes gardes et meme recalage que l'insertion.
    fn recycle(&self, entry_id: i64) -> Refusal {
        let Some(engine) = self.engine() else { return refused(NOT_HELD) };
        let done = self.orders.run(move || {
            let copy = engine.playlist().recycled_copy_of(entry_id)?;
            Some(playlist_edit_rules::apply_insert(engine.playlist(), copy, |_| 0, &engine.edit_context()).0)
        });
        let last = self.last.clone();
        Box::pin(async move {
            match done.await.flatten() {
                Some(verdict) => {
                    last.notice.replace(verdict.moved);
                    None
                }
                None => Some("Seul un élément déjà joué peut être recyclé.".to_owned()),
            }
        })
    }

    fn remove(&self, entry_id: i64) -> Refusal {
        self.edit(entry_id, PlaylistEdit::Remove, 0)
    }

    fn insert(&self, media_item_id: i64, at_end: bool) -> Refusal {
        self.insert_media(media_item_id, at_end.then_some(i32::MAX))
    }

    fn insert_at(&self, media_item_id: i64, index: i32) -> Refusal {
        self.insert_media(media_item_id, Some(index))
    }

    fn pause(&self) -> Refusal {
        self.transport("Pause", |engine| {
            engine.pause();
            None
        })
    }

    fn unpause(&self) -> Refusal {
        self.transport("Unpause", |engine| {
            engine.resume_paused();
            None
        })
    }

    fn can_set_gain(&self) -> bool {
        self.engine().is_some()
    }

    fn set_gain(&self, entry_id: i64, gain_db: f64) -> Refusal {
        self.order(move |engine| {
            let linear = if gain_db <= -60.0 { 0.0 } else { 10f64.powf(gain_db / 20.0) as f32 };
            engine.set_gain(entry_id, linear);
            None
        })
    }

    fn set_cues(&self, entry_id: i64, cues: CuePointsDto) -> Refusal {
        self.order(move |engine| engine.update_cues(entry_id, &cues, cues.fade_out_ms).err())
    }

    fn clear_played(&self) -> Refusal {
        self.order(|engine| {
            engine.playlist().remove_played(|_| true);
            None
        })
    }

    fn clear_pending(&self) -> Refusal {
        self.order(|engine| {
            engine.playlist().clear_pending();
            None
        })
    }

    fn remove_hour(&self, hour_start_utc: DateTime) -> Refusal {
        self.order(move |engine| {
            let removed = engine.playlist().remove_pending(|e| e.log_hour_utc() == Some(hour_start_utc));
            (removed == 0).then(|| "Aucune ligne à venir pour cette heure.".to_owned())
        })
    }

    /// La voix joue le fichier local (la prise, ou sa copie) ; refus du moteur rendu tel quel.
    fn set_overlay(&self, entry_id: i64, overlay: Option<VoiceOverlayDto>, local_file: Option<String>) -> Refusal {
        self.order(move |engine| {
            let mut overlay = overlay;
            if let Some((overlay, file)) = overlay.as_mut().zip(local_file.filter(|f| Path::new(f).is_file())) {
                overlay.file_path = file;
            }
            engine.update_overlay(entry_id, overlay.as_ref()).err()
        })
    }

    fn last_notice(&self) -> Option<String> {
        self.last.notice.borrow().clone()
    }

    fn last_inserted_index(&self) -> Option<i32> {
        self.last.inserted.get()
    }
}

/// Aiguillage : moteur local tant que le poste tient l'antenne en studio local, sinon telecommande du serveur.
pub struct SessionAirController {
    session: Arc<ClientSession>,
    remote: Rc<dyn AirController>,
    local: Rc<dyn AirController>,
}

impl SessionAirController {
    pub fn new(session: Arc<ClientSession>, remote: Rc<dyn AirController>, local: Rc<dyn AirController>) -> Rc<Self> {
        Rc::new(Self { session, remote, local })
    }

    fn target(&self) -> &dyn AirController {
        if self.session.holds_air() { &*self.local } else { &*self.remote }
    }
}

macro_rules! forward {
    ($($name:ident($($argument:ident: $type:ty),*) -> $out:ty => $target:ident;)*) => {$(
        fn $name(&self, $($argument: $type),*) -> $out {
            forward!(self $target).$name($($argument),*)
        }
    )*};
    ($self:ident target) => { $self.target() };
    // La programmation est sur le serveur, meme quand le studio tient l'antenne.
    ($self:ident remote) => { $self.remote };
}

impl AirController for SessionAirController {
    forward! {
        play_next() -> Refusal => target;
        fade() -> Refusal => target;
        stop() -> Refusal => target;
        stop_entry(entry_id: i64) -> Refusal => target;
        fade_entry(entry_id: i64) -> Refusal => target;
        set_mode(mode: PlayoutMode) -> Refusal => target;
        make_next(entry_id: i64) -> Refusal => target;
        move_to(entry_id: i64, new_index: i32) -> Refusal => target;
        play_now(entry_id: i64) -> Refusal => target;
        recycle(entry_id: i64) -> Refusal => target;
        remove(entry_id: i64) -> Refusal => target;
        insert(media_item_id: i64, at_end: bool) -> Refusal => target;
        insert_at(media_item_id: i64, index: i32) -> Refusal => target;
        pause() -> Refusal => target;
        unpause() -> Refusal => target;
        can_set_gain() -> bool => target;
        set_gain(entry_id: i64, gain_db: f64) -> Refusal => target;
        set_cues(entry_id: i64, cues: CuePointsDto) -> Refusal => target;
        clear_played() -> Refusal => target;
        load_next_hour() -> Refusal => remote;
        load_hour(hour_start_utc: DateTime, at_current_time: bool) -> Refusal => remote;
        remove_hour(hour_start_utc: DateTime) -> Refusal => target;
        clear_pending() -> Refusal => target;
        set_overlay(entry_id: i64, overlay: Option<VoiceOverlayDto>, local_file: Option<String>) -> Refusal => target;
        last_notice() -> Option<String> => target;
        last_inserted_index() -> Option<i32> => target;
    }
}
