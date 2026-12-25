use std::{
    fmt,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicI32, Ordering},
        mpsc::{RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use radio_audio::AudioError;
use radio_automation::{
    AutomationIncident, Subscription,
    cartwall::{CartStatus, Cartwall, CartwallLayout, CartwallMode},
};

type Order = Box<dyn FnOnce(&dyn Cartwall) -> Result<(), AudioError> + Send>;

/// Volets que le poste montre.
const WALLS: usize = 2;

#[derive(Default)]
struct Seen {
    /// Cases de la page montree par chaque volet.
    cells: [AtomicI32; WALLS],
    statuses: Mutex<[Vec<CartStatus>; WALLS]>,
}

impl Seen {
    fn refresh(&self, engine: &dyn Cartwall) {
        let mut statuses: [Vec<CartStatus>; WALLS] = Default::default();
        for (wall, list) in (0..).zip(&mut statuses) {
            let cells = self.cells[wall as usize].load(Ordering::Relaxed);
            list.extend((0..cells).map(|index| engine.status(index, wall)));
        }
        *self.statuses.lock().unwrap_or_else(PoisonError::into_inner) = statuses;
    }
}

/// Le moteur de cartwall vu du fil de l'interface. Le verrou du moteur peut attendre un fichier sur un partage lent : les ordres partent donc sur un fil a
/// part, dans leur ordre, et l'etat des cases y est releve pour l'ecran.
pub struct CartwallRemote {
    engine: Arc<dyn Cartwall>,
    seen: Arc<Seen>,
    /// `None` : tout se fait sur place (tests).
    orders: Option<Sender<Order>>,
    incident: Option<Subscription>,
}

impl fmt::Debug for CartwallRemote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CartwallRemote")
    }
}

impl CartwallRemote {
    const REFRESH: Duration = Duration::from_millis(30);

    /// Sans fil a part : pour un moteur qui ne fait jamais attendre.
    pub fn inline(engine: Arc<dyn Cartwall>) -> Self {
        Self {
            engine,
            seen: Arc::default(),
            orders: None,
            incident: None,
        }
    }

    pub fn new(engine: Arc<dyn Cartwall>) -> Self {
        let mut remote = Self::inline(engine);
        let (orders, received) = channel::<Order>();
        let (engine, seen) = (remote.engine.clone(), remote.seen.clone());
        let work = move || {
            loop {
                match received.recv_timeout(Self::REFRESH) {
                    Ok(order) => run(order, &*engine),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                seen.refresh(&*engine);
            }
        };
        match std::thread::Builder::new().name("cartouches".to_owned()).spawn(work) {
            Ok(_) => remote.orders = Some(orders),
            Err(error) => tracing::error!("Cartoucheur : {error}"),
        }
        remote
    }

    /// Un seul abonne, appele sur un fil du moteur.
    pub fn on_incident(&mut self, handler: impl Fn(&AutomationIncident) + Send + Sync + 'static) {
        self.incident = Some(self.engine.incident().subscribe(handler));
    }

    fn order(&self, order: impl FnOnce(&dyn Cartwall) -> Result<(), AudioError> + Send + 'static) {
        let order: Order = Box::new(order);
        match &self.orders {
            Some(orders) => {
                if let Err(refused) = orders.send(order) {
                    run(refused.0, &*self.engine);
                }
            }
            None => run(order, &*self.engine),
        }
    }

    pub fn load(&self, layout: CartwallLayout) {
        self.order(move |engine| engine.load(layout));
    }

    pub fn set_mode(&self, mode: CartwallMode) {
        self.order(move |engine| {
            engine.set_mode(mode);
            Ok(())
        });
    }

    /// Montre une page de `cells` cases dans un volet.
    pub fn select_page(&self, page_id: &str, cells: i32, wall: i32) {
        if let Some(count) = usize::try_from(wall).ok().and_then(|wall| self.seen.cells.get(wall)) {
            count.store(cells, Ordering::Relaxed);
        }
        let page_id = page_id.to_owned();
        self.order(move |engine| engine.select_page(&page_id, wall));
    }

    pub fn trigger(&self, index: i32, wall: i32) {
        self.order(move |engine| engine.trigger(index, wall));
    }

    pub fn stop(&self, index: i32, fade: bool, wall: i32) {
        self.order(move |engine| engine.stop(index, fade, wall));
    }

    pub fn stop_all(&self, fade: bool) {
        self.order(move |engine| engine.stop_all(fade));
    }

    pub fn status(&self, index: i32, wall: i32) -> CartStatus {
        if self.orders.is_none() {
            return self.engine.status(index, wall);
        }
        let statuses = self.seen.statuses.lock().unwrap_or_else(PoisonError::into_inner);
        let of_wall = usize::try_from(wall).ok().and_then(|wall| statuses.get(wall));
        let status = of_wall.zip(usize::try_from(index).ok()).and_then(|(list, index)| list.get(index));
        status.copied().unwrap_or_default()
    }

    pub fn last_trigger_latency_ms(&self) -> f64 {
        self.engine.last_trigger_latency_ms()
    }
}

fn run(order: Order, engine: &dyn Cartwall) {
    if let Err(error) = order(engine) {
        tracing::error!("Cartoucheur : {error}");
    }
}

impl Drop for CartwallRemote {
    fn drop(&mut self) {
        if let Some(incident) = self.incident.take() {
            self.engine.incident().unsubscribe(incident);
        }
    }
}
