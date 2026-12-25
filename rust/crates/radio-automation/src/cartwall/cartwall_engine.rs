//! Porte de `CartwallEngine.cs`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use radio_audio::{
    AudioEngine, AudioError, AudioEventKind, AudioEventSubscription, FadeCurve, MixBus, Player, PlayerItem, PlayerState, TimeSpan,
    stopwatch,
};
use radio_contracts::DateTime;

use crate::automation_engine::AutomationIncident;
use crate::cartwall::cartwall_model::{CartCell, CartPage, CartwallLayout, CartwallMode};
use crate::event::Event;
use crate::sync::{join_timeout, lock, spawn};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CartState {
    #[default]
    Empty = 0,
    Loading = 1,
    Ready = 2,
    Playing = 3,
    Error = 4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CartStatus {
    pub state: CartState,
    pub position_ms: i32,
    pub remaining_ms: i32,
    pub duration_ms: i32,
}

/// Contrat du moteur de cartwall, `ICartwallEngine` en C# (le poste n'en connait pas plus). Un cartwall a un ou plusieurs **murs** : chaque mur affiche une page et a ses
/// propres players, tous precharges ; le poste en montre deux cote a cote (complement 2026-11). Le mur 0 est le premier : les appels sans numero de mur s'y appliquent en C#.
///
/// Une commande echoue seulement si le moteur audio la refuse (moteur ferme, file de commandes pleine).
pub trait Cartwall: Send + Sync {
    /// Copie de la disposition en service.
    fn layout(&self) -> CartwallLayout;
    fn mode(&self) -> CartwallMode;
    fn set_mode(&self, mode: CartwallMode);
    fn load(&self, layout: CartwallLayout) -> Result<(), AudioError>;
    /// Affiche une page sur un mur : ses cellules sont prechargees ; ce qui jouait sur ce mur va jusqu'au bout.
    fn select_page(&self, page_id: &str, wall: i32) -> Result<(), AudioError>;
    /// Page affichee sur un mur (`None` : aucune, ou mur inconnu).
    fn page_on(&self, wall: i32) -> Option<CartPage>;
    /// Page affichee sur le mur 0.
    fn active_page(&self) -> Option<CartPage> {
        self.page_on(0)
    }
    /// Declenche la cellule d'un mur : demarre si prete, arrete (avec fondu) si elle joue, ou qu'elle ait ete lancee. En SOLO, tout ce qui joue ailleurs, autres murs
    /// compris, est fondu.
    fn trigger(&self, index: i32, wall: i32) -> Result<(), AudioError>;
    /// Avec fondu par defaut en C#.
    fn stop(&self, index: i32, fade: bool, wall: i32) -> Result<(), AudioError>;
    /// Arrete tout ce qui joue, sur tous les murs.
    fn stop_all(&self, fade: bool) -> Result<(), AudioError>;
    fn status(&self, index: i32, wall: i32) -> CartStatus;
    /// Latence commande -> premiere frame rendue du dernier declenchement (ms).
    fn last_trigger_latency_ms(&self) -> f64;
    /// Etat d'une cellule du mur 0.
    fn cell_changed(&self) -> &Event<(i32, CartState)>;
    fn incident(&self) -> &Event<AutomationIncident>;
}

/// Cartwall : un player dedie par cellule de la page de chaque mur, tous precharges (Ready) pour un depart immediat. Le declenchement n'attend rien : le player est deja pret,
/// la commande part au thread audio, le son sort au bloc suivant. Solo : les autres cellules qui jouent (tous murs confondus) sont fondues. Mix : superposition. Apres
/// lecture, la cellule est rechargee. Un cart qui joue reste celui de sa page et de sa case : quand son mur change de page, il continue jusqu'au bout sur un player a part, la
/// case de la nouvelle page est prechargee a cote, et la case d'origine le montre de nouveau (et l'arrete) si sa page revient a l'ecran.
pub struct CartwallEngine {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    audio: Arc<AudioEngine>,
    bus: Arc<MixBus>,
    gate: Mutex<Gate>,
    running: AtomicBool,
    last_latency: AtomicU64,
    cell_changed: Event<(i32, CartState)>,
    incident: Event<AutomationIncident>,
}

struct Gate {
    layout: CartwallLayout,
    walls: Vec<Wall>,
    /// Carts lances sur une page qui n'est plus affichee sur leur mur : ils jouent jusqu'au bout, puis leur player redevient libre.
    detached: Vec<Slot>,
    spare: Vec<Slot>,
    notices: Vec<Notice>,
}

/// Ce qui est a annoncer une fois le verrou rendu.
enum Notice {
    Cell(i32, CartState),
    Incident(AutomationIncident),
}

/// Un mur : la page qu'il affiche (rang dans la disposition) et ses players (autant que de cellules dans la plus grande page qu'il a montree).
#[derive(Default)]
struct Wall {
    page: Option<usize>,
    slots: Vec<Slot>,
}

struct Slot {
    player: Arc<Player>,
    cell: Option<CartCell>,
    /// Page et case de l'element charge : un cart qui joue garde son identite quand son mur change de page.
    page_id: Option<String>,
    index: i32,
    state: CartState,
    /// Arret demande (STOP, fondu, SOLO) : une case en boucle ne repart pas a la fin du fondu.
    stop_requested: bool,
    trigger_ticks: i64,
}

impl CartwallEngine {
    /// Nombre de murs au plus (le poste en montre deux) : une demande au-dela est ignoree.
    pub const MAX_WALLS: i32 = 4;

    pub fn new(audio: Arc<AudioEngine>, bus: Arc<MixBus>) -> Self {
        let events = audio.subscribe_events();
        let shared = Arc::new(Shared {
            audio,
            bus,
            gate: Mutex::new(Gate {
                layout: CartwallLayout::standard(),
                walls: vec![Wall::default()],
                detached: Vec::new(),
                spare: Vec::new(),
                notices: Vec::new(),
            }),
            running: AtomicBool::new(true),
            last_latency: AtomicU64::new(0),
            cell_changed: Event::new(),
            incident: Event::new(),
        });
        let thread = spawn("Cartwall", true, {
            let shared = shared.clone();
            move || shared.run(&events)
        });
        CartwallEngine {
            shared,
            thread: Some(thread),
        }
    }

    /// Recharge la page de chaque mur (un fichier manquant est revenu).
    pub fn refresh(&self) -> Result<(), AudioError> {
        self.shared
            .locked(|gate| (0..gate.walls.len()).try_for_each(|wall| self.shared.activate_page(gate, wall, gate.walls[wall].page)))
    }
}

impl Cartwall for CartwallEngine {
    fn layout(&self) -> CartwallLayout {
        lock(&self.shared.gate).layout.clone()
    }

    fn mode(&self) -> CartwallMode {
        lock(&self.shared.gate).layout.mode
    }

    fn set_mode(&self, mode: CartwallMode) {
        lock(&self.shared.gate).layout.mode = mode;
    }

    /// Nouvelle disposition : le mur 0 revient a la premiere page ; les autres murs gardent leur page si elle existe encore (meme identifiant), sinon ils n'affichent plus rien
    /// jusqu'au prochain [`select_page`](Cartwall::select_page).
    fn load(&self, layout: CartwallLayout) -> Result<(), AudioError> {
        self.shared.locked(|gate| {
            let old = std::mem::replace(&mut gate.layout, layout);
            for wall in 0..gate.walls.len() {
                let page = match gate.walls[wall].page {
                    _ if wall == 0 => (!gate.layout.pages.is_empty()).then_some(0),
                    Some(shown) => gate.page_index(&old.pages[shown].id),
                    None => None,
                };
                self.shared.activate_page(gate, wall, page)?;
            }
            Ok(())
        })
    }

    fn select_page(&self, page_id: &str, wall: i32) -> Result<(), AudioError> {
        self.shared.locked(|gate| {
            if !(0..Self::MAX_WALLS).contains(&wall) {
                return Ok(());
            }
            let wall = wall as usize;
            while gate.walls.len() <= wall {
                gate.walls.push(Wall::default());
            }
            match gate.page_index(page_id) {
                Some(page) if gate.walls[wall].page != Some(page) => self.shared.activate_page(gate, wall, Some(page)),
                _ => Ok(()),
            }
        })
    }

    fn page_on(&self, wall: i32) -> Option<CartPage> {
        let gate = lock(&self.shared.gate);
        let page = gate.walls.get(usize::try_from(wall).ok()?)?.page?;
        Some(gate.layout.pages[page].clone())
    }

    fn trigger(&self, index: i32, wall: i32) -> Result<(), AudioError> {
        self.shared.locked(|gate| {
            let Some((wall, i)) = gate.locate(index, wall) else { return Ok(()) };
            let default_fade = gate.layout.default_fade_out_ms;
            if let Some(playing) = gate.playing_for(wall, index) {
                return playing.fade(default_fade);
            }
            let id = gate.walls[wall].slots[i].player.id();
            // Play() attend Ready dans le player : une cellule en cours de chargement part aussi, sans blocage ici.
            if !matches!(gate.walls[wall].slots[i].state, CartState::Ready | CartState::Loading) {
                return Ok(());
            }
            if gate.layout.mode == CartwallMode::Solo {
                gate.all_slots()
                    .filter(|s| s.player.id() != id && s.state == CartState::Playing)
                    .try_for_each(|s| s.fade(default_fade))?;
            }
            let slot = &mut gate.walls[wall].slots[i];
            slot.trigger_ticks = stopwatch::timestamp();
            slot.player.play()?;
            slot.set_state(&mut gate.notices, wall == 0, index, CartState::Playing);
            Ok(())
        })
    }

    fn stop(&self, index: i32, fade: bool, wall: i32) -> Result<(), AudioError> {
        self.shared.locked(|gate| {
            let default_fade = gate.layout.default_fade_out_ms;
            let Some(wall) = usize::try_from(wall).ok().filter(|w| *w < gate.walls.len()) else {
                return Ok(());
            };
            match gate.playing_for(wall, index) {
                Some(slot) => slot.halt(fade, default_fade),
                None => Ok(()),
            }
        })
    }

    fn stop_all(&self, fade: bool) -> Result<(), AudioError> {
        self.shared.locked(|gate| {
            let default_fade = gate.layout.default_fade_out_ms;
            gate.all_slots()
                .filter(|s| s.state == CartState::Playing)
                .try_for_each(|s| s.halt(fade, default_fade))
        })
    }

    fn status(&self, index: i32, wall: i32) -> CartStatus {
        let mut gate = lock(&self.shared.gate);
        let Some((wall, i)) = gate.locate(index, wall) else {
            return CartStatus::default();
        };
        let slot = match gate.playing_for(wall, index) {
            Some(playing) => &*playing,
            None => &gate.walls[wall].slots[i],
        };
        let mut duration = slot
            .cell
            .as_ref()
            .map_or(0, |c| (c.cues.cue_out_ms.unwrap_or(c.duration_ms) - c.cues.cue_in_ms).max(0));
        if duration == 0 && slot.player.total_frames() > 0 {
            // duree inconnue de la disposition : celle du fichier charge
            duration = (slot.player.total_frames() * 1000 / i64::from(slot.player.format().sample_rate)) as i32;
        }
        let position = if slot.state == CartState::Playing {
            slot.player.position().total_milliseconds() as i32
        } else {
            0
        };
        CartStatus {
            state: slot.state,
            position_ms: position,
            remaining_ms: (duration - position).max(0),
            duration_ms: duration,
        }
    }

    fn last_trigger_latency_ms(&self) -> f64 {
        f64::from_bits(self.shared.last_latency.load(Ordering::Relaxed))
    }

    fn cell_changed(&self) -> &Event<(i32, CartState)> {
        &self.shared.cell_changed
    }

    fn incident(&self) -> &Event<AutomationIncident> {
        &self.shared.incident
    }
}

impl Gate {
    fn page_index(&self, id: &str) -> Option<usize> {
        self.layout.pages.iter().position(|p| p.id == id)
    }

    fn locate(&self, index: i32, wall: i32) -> Option<(usize, usize)> {
        let (wall, index) = (usize::try_from(wall).ok()?, usize::try_from(index).ok()?);
        (index < self.walls.get(wall)?.slots.len()).then_some((wall, index))
    }

    fn all_slots(&mut self) -> impl Iterator<Item = &mut Slot> {
        self.walls.iter_mut().flat_map(|w| &mut w.slots).chain(&mut self.detached)
    }

    /// Le player qui joue la case `index` de la page affichee sur le mur, sur n'importe quel mur ou mis a part.
    fn playing_for(&mut self, wall: usize, index: i32) -> Option<&mut Slot> {
        let page = &self.layout.pages[self.walls[wall].page?].id;
        self.walls
            .iter_mut()
            .flat_map(|w| &mut w.slots)
            .chain(&mut self.detached)
            .find(|s| s.state == CartState::Playing && s.index == index && s.page_id.as_ref() == Some(page))
    }
}

impl Slot {
    fn set_state(&mut self, notices: &mut Vec<Notice>, on_first_wall: bool, index: i32, state: CartState) {
        if self.state != state {
            self.state = state;
            if on_first_wall {
                notices.push(Notice::Cell(index, state));
            }
        }
    }

    fn load(
        &mut self,
        notices: &mut Vec<Notice>,
        on_first_wall: bool,
        cell: Option<CartCell>,
        index: i32,
        page_id: Option<String>,
    ) -> Result<(), AudioError> {
        self.stop_requested = false;
        self.page_id = page_id;
        self.index = index;
        self.cell = cell;
        let Some(cell) = self.cell.as_ref().filter(|c| c.has_content()) else {
            self.player.stop()?;
            self.set_state(notices, on_first_wall, index, CartState::Empty);
            return Ok(());
        };
        let path = cell.file_path.clone().unwrap_or_default();
        if !Path::new(&path).is_file() {
            let missing = format!("Cartwall « {} » : fichier manquant {path}", cell.label);
            self.set_state(notices, on_first_wall, index, CartState::Error);
            notices.push(incident(missing));
            return Ok(());
        }
        let ms = |v: i32| TimeSpan::from_millis(v.into());
        self.player.load(PlayerItem {
            gain_db: cell.cues.gain_db,
            tag: index.into(),
            ..PlayerItem::new(path, ms(cell.cues.cue_in_ms), cell.cues.cue_out_ms.map(ms), None, TimeSpan::ZERO)
        })?;
        self.set_state(notices, on_first_wall, index, CartState::Loading);
        Ok(())
    }

    /// Recharge le meme contenu ; `restart` : la boucle repart aussitot, sauf si le fichier a disparu entre-temps (la case reste en erreur, un seul incident).
    fn reload(&mut self, notices: &mut Vec<Notice>, on_first_wall: bool, index: i32, restart: bool) -> Result<(), AudioError> {
        let (cell, page_id) = (self.cell.take(), self.page_id.take());
        self.load(notices, on_first_wall, cell, index, page_id)?;
        if restart && self.state == CartState::Loading {
            self.player.play()?;
            self.set_state(notices, on_first_wall, index, CartState::Playing);
        }
        Ok(())
    }

    /// La lecture vient de finir et la case doit repartir.
    fn loops(&self, player: PlayerState) -> bool {
        self.cell.as_ref().is_some_and(|c| c.r#loop) && player == PlayerState::Ended && !self.stop_requested
    }

    fn fade(&mut self, default_ms: i32) -> Result<(), AudioError> {
        self.stop_requested = true;
        match self.cell.as_ref().map_or(default_ms, |c| c.fade_out_ms) {
            ..=0 => self.player.stop(),
            ms => self.player.fade_out(TimeSpan::from_millis(ms.into()), FadeCurve::Logarithmic),
        }
    }

    fn halt(&mut self, fade: bool, default_ms: i32) -> Result<(), AudioError> {
        if fade {
            return self.fade(default_ms);
        }
        self.stop_requested = true;
        self.player.stop()
    }

    fn watch(&mut self, notices: &mut Vec<Notice>, on_first_wall: bool, index: i32) -> Result<(), AudioError> {
        let player = self.player.state();
        match self.state {
            CartState::Loading if player == PlayerState::Ready => self.set_state(notices, on_first_wall, index, CartState::Ready),
            CartState::Loading | CartState::Ready if player == PlayerState::Error => {
                self.set_state(notices, on_first_wall, index, CartState::Error);
                let label = self.cell.as_ref().map_or("", |c| &c.label);
                notices.push(incident(format!("Cartwall « {label} » : fichier illisible")));
            }
            // Termine ou coupe : on recharge pour le prochain appui (ou on boucle).
            CartState::Playing if matches!(player, PlayerState::Ended | PlayerState::Error) => {
                return self.reload(notices, on_first_wall, index, self.loops(player));
            }
            _ => {}
        }
        Ok(())
    }
}

fn incident(message: String) -> Notice {
    tracing::warn!("Incident fichier : {message}");
    Notice::Incident(AutomationIncident {
        at_utc: DateTime::utc_now(),
        kind: "fichier".to_owned(),
        message,
        entry_id: None,
    })
}

impl Shared {
    /// Travaille sous le verrou, puis annonce une fois le verrou rendu : un abonne peut rappeler le cartwall.
    fn locked(&self, work: impl FnOnce(&mut Gate) -> Result<(), AudioError>) -> Result<(), AudioError> {
        let mut gate = lock(&self.gate);
        let result = work(&mut gate);
        let notices = std::mem::take(&mut gate.notices);
        drop(gate);
        for notice in notices {
            match notice {
                Notice::Cell(index, state) => self.cell_changed.raise(&(index, state)),
                Notice::Incident(incident) => self.incident.raise(&incident),
            }
        }
        result
    }

    fn take_slot(&self, gate: &mut Gate) -> Result<Slot, AudioError> {
        if let Some(slot) = gate.spare.pop() {
            return Ok(slot);
        }
        Ok(Slot {
            player: self.audio.create_player(&self.bus)?,
            cell: None,
            page_id: None,
            index: 0,
            state: CartState::Empty,
            stop_requested: false,
            trigger_ticks: 0,
        })
    }

    /// Un jingle lance ne s'arrete pas parce qu'on change d'onglet : s'il appartient a une autre page, il continue sur son player, mis a part, et la case de la nouvelle page
    /// recoit un autre player ; les autres slots sont recharges avec la nouvelle page.
    fn activate_page(&self, gate: &mut Gate, wall: usize, page: Option<usize>) -> Result<(), AudioError> {
        gate.walls[wall].page = page;
        let capacity = page.map_or(0, |p| gate.layout.pages[p].capacity().max(0) as usize);
        while gate.walls[wall].slots.len() < capacity {
            let slot = self.take_slot(gate)?;
            gate.walls[wall].slots.push(slot);
        }
        for i in 0..gate.walls[wall].slots.len() {
            let index = i as i32;
            let page = page.map(|p| &gate.layout.pages[p]);
            let page_id = page.map(|p| p.id.clone());
            let cell = page.filter(|_| i < capacity).map(|p| p.cell(index));
            let slot = &mut gate.walls[wall].slots[i];
            if slot.state == CartState::Playing {
                if i < capacity && slot.page_id == page_id {
                    slot.cell = cell; // meme page (edition) : le son continue
                    continue;
                }
                let free = self.take_slot(gate)?;
                let playing = std::mem::replace(&mut gate.walls[wall].slots[i], free);
                gate.detached.push(playing);
            }
            gate.walls[wall].slots[i].load(&mut gate.notices, wall == 0, cell, index, page_id)?;
        }
        Ok(())
    }

    fn run(&self, events: &AudioEventSubscription) {
        while self.running.load(Ordering::Acquire) {
            if let Err(error) = self.locked(watch_all) {
                tracing::error!("Cartwall : {error}");
            }
            // Latence : on observe les evenements PlayerStarted de nos players, sur notre propre file.
            while let Some(event) = events.reader().try_read() {
                if event.kind != AudioEventKind::PlayerStarted {
                    continue;
                }
                let mut gate = lock(&self.gate);
                let triggered = gate
                    .all_slots()
                    .find(|s| s.player.id() == event.player_id)
                    .map_or(0, |s| s.trigger_ticks);
                if triggered != 0 {
                    let ms = (event.timestamp_ticks - triggered) as f64 * 1000.0 / stopwatch::FREQUENCY as f64;
                    self.last_latency.store(ms.to_bits(), Ordering::Relaxed);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn watch_all(gate: &mut Gate) -> Result<(), AudioError> {
    let Gate {
        walls,
        detached,
        spare,
        notices,
        ..
    } = gate;
    for (w, wall) in walls.iter_mut().enumerate() {
        for (i, slot) in wall.slots.iter_mut().enumerate() {
            slot.watch(notices, w == 0, i as i32)?;
        }
    }
    // Carts mis a part : ils vont au bout (ou bouclent), puis leur player redevient libre.
    for k in (0..detached.len()).rev() {
        let slot = &mut detached[k];
        let player = slot.player.state();
        if slot.state == CartState::Playing {
            if !matches!(player, PlayerState::Ended | PlayerState::Error) {
                continue;
            }
            if slot.loops(player) {
                slot.reload(notices, false, slot.index, true)?;
                continue;
            }
        }
        let mut slot = detached.remove(k);
        slot.state = CartState::Empty;
        slot.cell = None;
        slot.page_id = None;
        spare.push(slot);
    }
    Ok(())
}

impl Drop for CartwallEngine {
    /// Arrete la boucle, coupe ce qui joue et rend les players : le moteur audio survit au cartwall.
    fn drop(&mut self) {
        self.shared.running.store(false, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            join_timeout(thread, Duration::from_secs(1));
        }
        let mut gate = lock(&self.shared.gate);
        let Gate {
            walls, detached, spare, ..
        } = &mut *gate;
        for slot in walls.iter().flat_map(|w| &w.slots).chain(detached.iter()).chain(spare.iter()) {
            // un moteur audio deja ferme n'a plus rien a couper ni a reprendre
            let _ = slot.player.stop();
            let _ = self.shared.audio.release_player(&slot.player, &self.shared.bus);
        }
    }
}
