//! Travail du fil de l'interface : appels postes, minuteries, taches asynchrones.
//!
//! Le temps est donne par celui qui fait tourner le fil (la fenetre, ou un test) : un test avance donc l'horloge sans attendre.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    fmt,
    pin::Pin,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

use super::run_watches;

/// Tours au bout desquels le fil rend la main, meme si du travail en poste toujours.
const MAX_ROUNDS: u32 = 1000;

type Task = Box<dyn FnOnce()>;
type SentTask = Box<dyn FnOnce() + Send>;
type Notify = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shared {
    tasks: Mutex<VecDeque<SentTask>>,
    woken: Mutex<Vec<u64>>,
    notify: Mutex<Option<Notify>>,
}

impl Shared {
    fn wake(&self) {
        if let Some(notify) = &*self.notify.lock().unwrap_or_else(PoisonError::into_inner) {
            notify();
        }
    }
}

struct Scheduled {
    due: Duration,
    /// `None` pour une minuterie qui ne sonne qu'une fois.
    period: Option<Duration>,
    run: Rc<dyn Fn()>,
}

type Running = Pin<Box<dyn Future<Output = ()>>>;

#[derive(Default)]
struct State {
    shared: Arc<Shared>,
    now: Cell<Duration>,
    posted: RefCell<VecDeque<Task>>,
    futures: RefCell<HashMap<u64, Running>>,
    timers: RefCell<HashMap<u64, Scheduled>>,
    next: Cell<u64>,
}

impl State {
    fn number(&self) -> u64 {
        self.next.replace(self.next.get() + 1)
    }
}

thread_local! {
    static STATE: Rc<State> = Rc::default();
}

fn state() -> Rc<State> {
    STATE.with(Rc::clone)
}

/// File de travail du fil courant.
#[derive(Debug, Clone, Copy)]
pub struct Dispatcher;

impl Dispatcher {
    /// Fait un travail au prochain tour (`Dispatcher.UIThread.Post`).
    pub fn post(task: impl FnOnce() + 'static) {
        let state = state();
        state.posted.borrow_mut().push_back(Box::new(task));
        state.shared.wake();
    }

    /// Acces a ce fil depuis un autre.
    pub fn remote() -> Remote {
        Remote(state().shared.clone())
    }

    /// Lance une tache asynchrone sur ce fil. Son attente ne le bloque pas.
    pub fn spawn(future: impl Future<Output = ()> + 'static) {
        let state = state();
        let id = state.number();
        state.futures.borrow_mut().insert(id, Box::pin(future));
        TaskWaker {
            id,
            shared: state.shared.clone(),
        }
        .send();
    }

    /// Appelle `run` a intervalle regulier (`DispatcherTimer`), jusqu'a ce que la minuterie soit lachee.
    pub fn every(period: Duration, run: impl Fn() + 'static) -> Timer {
        Self::schedule(period, Some(period), Rc::new(run))
    }

    /// Appelle `run` une seule fois, sauf si la minuterie est lachee avant.
    pub fn after(delay: Duration, run: impl FnOnce() + 'static) -> Timer {
        let run = Cell::new(Some(run));
        let once = move || {
            if let Some(run) = run.take() {
                run();
            }
        };
        Self::schedule(delay, None, Rc::new(once))
    }

    fn schedule(delay: Duration, period: Option<Duration>, run: Rc<dyn Fn()>) -> Timer {
        let state = state();
        let id = state.number();
        let due = state.now.get() + delay;
        state.timers.borrow_mut().insert(id, Scheduled { due, period, run });
        state.shared.wake();
        Timer(id)
    }

    /// Temps ecoule du fil, au dernier appel de `run`.
    pub fn now() -> Duration {
        state().now.get()
    }

    /// Avance l'horloge et fait tout le travail en attente. Rend l'heure de la prochaine minuterie.
    pub fn run(now: Duration) -> Option<Duration> {
        let state = state();
        state.now.set(now.max(state.now.get()));
        fire(&state);
        for _ in 0..MAX_ROUNDS {
            let sent = std::mem::take(&mut *state.shared.tasks.lock().unwrap_or_else(PoisonError::into_inner));
            let posted = state.posted.take();
            let woken = std::mem::take(&mut *state.shared.woken.lock().unwrap_or_else(PoisonError::into_inner));
            let is_idle = sent.is_empty() && posted.is_empty() && woken.is_empty();
            sent.into_iter().for_each(|task| task());
            posted.into_iter().for_each(|task| task());
            woken.into_iter().for_each(|id| poll(&state, id));
            if !run_watches() && is_idle {
                break;
            }
        }
        state.timers.borrow().values().map(|timer| timer.due).min()
    }

    /// Avance l'horloge d'une duree, minuterie par minuterie : pour les tests.
    pub fn advance(duration: Duration) {
        let end = Self::now() + duration;
        while let Some(due) = Self::run(Self::now()).filter(|due| *due <= end) {
            Self::run(due);
        }
        Self::run(end);
    }

    /// Lache le travail en attente : a appeler avant la fin du fil. Laisse a la destruction des donnees du fil, une tache en cours previendrait en
    /// partant un ViewModel dont le suivi n'existe plus, ce qui arrete le programme.
    pub fn clear() {
        let state = state();
        // Une tache lachee peut en poster une autre.
        for _ in 0..MAX_ROUNDS {
            let (futures, timers, posted) = (state.futures.take(), state.timers.take(), state.posted.take());
            if futures.is_empty() && timers.is_empty() && posted.is_empty() {
                break;
            }
        }
    }

    /// Appele, de n'importe quel fil, quand du travail arrive : reveille la boucle de la fenetre.
    pub fn set_notify(notify: impl Fn() + Send + Sync + 'static) {
        *state().shared.notify.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(notify));
    }
}

/// Fait sonner les minuteries echues, de la plus ancienne a la plus recente. Un retard de plusieurs periodes ne compte qu'une fois.
fn fire(state: &State) {
    let now = state.now.get();
    let mut due: Vec<(Duration, u64)> = state
        .timers
        .borrow()
        .iter()
        .filter(|(_, t)| t.due <= now)
        .map(|(id, t)| (t.due, *id))
        .collect();
    due.sort_unstable();
    for (_, id) in due {
        let mut timers = state.timers.borrow_mut();
        // Une minuterie precedente a pu l'arreter.
        let Some(timer) = timers.get_mut(&id) else { continue };
        let run = timer.run.clone();
        let removed = if let Some(period) = timer.period {
            timer.due = now + period;
            None
        } else {
            timers.remove(&id)
        };
        drop(timers);
        run();
        drop(removed);
    }
}

fn poll(state: &State, id: u64) {
    let Some(mut future) = state.futures.borrow_mut().remove(&id) else {
        return;
    };
    let waker = Waker::from(Arc::new(TaskWaker {
        id,
        shared: state.shared.clone(),
    }));
    if future.as_mut().poll(&mut Context::from_waker(&waker)).is_pending() {
        state.futures.borrow_mut().insert(id, future);
    }
}

struct TaskWaker {
    id: u64,
    shared: Arc<Shared>,
}

impl TaskWaker {
    fn send(&self) {
        self.shared.woken.lock().unwrap_or_else(PoisonError::into_inner).push(self.id);
        self.shared.wake();
    }
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.send();
    }
}

/// Une minuterie. La lacher l'arrete.
#[must_use = "lacher la minuterie l'arrete"]
#[derive(Debug)]
pub struct Timer(u64);

impl Drop for Timer {
    fn drop(&mut self) {
        // L'action est liberee une fois la table rendue.
        let removed = STATE.try_with(|state| state.timers.try_borrow_mut().ok()?.remove(&self.0));
        drop(removed);
    }
}

/// Attend sans bloquer le fil (`Task.Delay`).
pub async fn delay(duration: Duration) {
    let ready = Rc::new(Cell::new(false));
    let waker: Rc<RefCell<Option<Waker>>> = Rc::default();
    let _timer = Dispatcher::after(duration, {
        let (ready, waker) = (ready.clone(), waker.clone());
        move || {
            ready.set(true);
            if let Some(waker) = waker.take() {
                waker.wake();
            }
        }
    });
    std::future::poll_fn(|context| {
        if ready.get() {
            return Poll::Ready(());
        }
        waker.replace(Some(context.waker().clone()));
        Poll::Pending
    })
    .await;
}

/// Envoie du travail au fil de l'interface depuis un autre.
#[derive(Clone)]
pub struct Remote(Arc<Shared>);

impl Remote {
    pub fn post(&self, task: impl FnOnce() + Send + 'static) {
        self.0
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(Box::new(task));
        self.0.wake();
    }
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Remote")
    }
}
