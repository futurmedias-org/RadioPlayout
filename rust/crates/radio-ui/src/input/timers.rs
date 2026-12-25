//! Travail remis a plus tard par un controle : il recoit l'arbre, ce qu'une minuterie du `Dispatcher` seule ne peut pas donner.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    time::Duration,
};

use crate::{
    model::{Dispatcher, Timer},
    tree::{ElementId, Tree},
};

/// Numero d'une minuterie de l'arbre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerId(u64);

type Task = Rc<dyn Fn(&mut Tree)>;
type Asked = dyn Fn(&mut Tree, ElementId);

/// Travail en attente, avec l'element qui l'a demande.
type AskedQueue = Rc<RefCell<Vec<(ElementId, Weak<Asked>)>>>;

struct Pending {
    /// La lacher l'arrete.
    _timer: Timer,
    repeats: bool,
    run: Task,
}

#[derive(Default)]
pub(crate) struct Timers {
    pending: HashMap<u64, Pending>,
    /// Minuteries sonnees, que l'arbre n'a pas encore servies.
    rung: Rc<RefCell<Vec<u64>>>,
    /// Travail demande par des abonnements.
    asked: AskedQueue,
    next: u64,
}

impl Tree {
    /// Appelle `run` dans un certain temps.
    pub fn after(&mut self, delay: Duration, run: impl FnOnce(&mut Self) + 'static) -> TimerId {
        let run = std::cell::Cell::new(Some(run));
        let once = move |tree: &mut Self| {
            if let Some(run) = run.take() {
                run(tree);
            }
        };
        self.schedule(false, Rc::new(once), |ring| Dispatcher::after(delay, ring))
    }

    /// Appelle `run` a intervalle regulier, jusqu'a `cancel`.
    pub fn every(&mut self, period: Duration, run: impl Fn(&mut Self) + 'static) -> TimerId {
        self.schedule(true, Rc::new(run), |ring| Dispatcher::every(period, ring))
    }

    /// Appelle `run` au prochain tour (`Dispatcher.UIThread.Post`).
    pub fn post(&mut self, run: impl FnOnce(&mut Self) + 'static) {
        self.after(Duration::ZERO, run);
    }

    /// Donne a un abonnement, qui ne recoit pas l'arbre, de quoi y demander un travail : `run` est appele au prochain tour. Il ne l'est plus quand l'element
    /// a disparu ou que la demande a ete lachee.
    pub fn asked(&mut self, id: ElementId, run: impl Fn(&mut Self, ElementId) + 'static) -> impl Fn() + 'static {
        let queue = self.input.timers.asked.clone();
        let run: Rc<Asked> = Rc::new(run);
        move || {
            let (queue, run) = (queue.clone(), Rc::downgrade(&run));
            Dispatcher::post(move || queue.borrow_mut().push((id, run)));
        }
    }

    fn schedule(&mut self, repeats: bool, run: Task, start: impl FnOnce(Box<dyn Fn()>) -> Timer) -> TimerId {
        let timers = &mut self.input.timers;
        let id = timers.next;
        timers.next += 1;
        let rung = timers.rung.clone();
        let timer = start(Box::new(move || rung.borrow_mut().push(id)));
        timers.pending.insert(
            id,
            Pending {
                _timer: timer,
                repeats,
                run,
            },
        );
        TimerId(id)
    }

    /// Arrete une minuterie. Une minuterie deja sonnee n'a rien a arreter.
    pub fn cancel(&mut self, timer: TimerId) {
        self.input.timers.pending.remove(&timer.0);
    }

    /// Fait le travail des minuteries sonnees. Rend vrai s'il y en avait.
    fn run_rung(&mut self) -> bool {
        let rung = self.input.timers.rung.take();
        for id in &rung {
            let timers = &mut self.input.timers.pending;
            let run = match timers.get(id) {
                Some(pending) if pending.repeats => pending.run.clone(),
                Some(_) => match timers.remove(id) {
                    Some(pending) => pending.run,
                    None => continue,
                },
                None => continue,
            };
            run(self);
        }
        let asked = self.input.timers.asked.take();
        for (id, run) in &asked {
            if let Some(run) = run.upgrade().filter(|_| self.get(*id).is_some()) {
                run(self, *id);
            }
        }
        !rung.is_empty() || !asked.is_empty()
    }

    /// Un tour de l'interface : travail en attente, minuteries echues, mise en page, et ce que la souris survole ensuite. Rend l'heure de la prochaine minuterie.
    /// La fenetre l'appelle a chaque evenement et avant chaque image.
    pub fn tick(&mut self, now: Duration) -> Option<Duration> {
        /// Tours au bout desquels l'interface rend la main, meme si une minuterie sans delai se relance toujours.
        const MAX_ROUNDS: u32 = 20;
        let mut next = Dispatcher::run(now);
        for _ in 0..MAX_ROUNDS {
            let worked = self.run_rung();
            self.settle();
            if !worked {
                break;
            }
            next = Dispatcher::run(now);
        }
        let frame = self.advance_transitions(now);
        self.settle();
        next.into_iter().chain(frame).min()
    }

    /// Avance l'horloge minuterie par minuterie : pour les tests.
    pub fn advance(&mut self, duration: Duration) {
        let end = Dispatcher::now() + duration;
        while let Some(due) = self.tick(Dispatcher::now()).filter(|due| *due <= end) {
            // Une minuterie echue pendant ce tour sonne au suivant, a la meme heure.
            self.tick(due);
        }
        self.tick(end);
    }

    /// Remet la mise en page a jour, puis ce qui en depend : focus perdu, proprietes suivies, curseurs. Rend vrai si quelque chose a change.
    pub(crate) fn settle(&mut self) -> bool {
        /// Tours au bout desquels deux reglages qui se contredisent sont laisses tels quels.
        const MAX_ROUNDS: u32 = 8;
        let Some(size) = self.window_size() else { return false };
        let mut changed = self.hover_after_drawing();
        for _ in 0..MAX_ROUNDS {
            let followed = self.follow_state();
            self.start_transitions();
            self.layout(size);
            let dropped = self.drop_lost_focus();
            let watched = self.run_watchers();
            let revealed = self.reveal_carets();
            changed |= followed || dropped || watched || revealed;
            if !followed && !dropped && !watched && !revealed && !self.needs_layout() {
                break;
            }
        }
        changed
    }
}
