use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use super::AudioEvent;
use crate::sync::lock;

/// Evenements gardes pour un lecteur qui ne lit pas (poste en telecommande, moteur arrete) : au-dela, le plus ancien part. Jamais bloquant,
/// memoire bornee.
const EVENT_BACKLOG: usize = 4096;

#[derive(Default)]
struct State {
    items: VecDeque<AudioEvent>,
    closed: bool,
    wakers: Vec<Waker>,
}

/// File bornee d'evenements (`Channel` borne en `DropOldest`). Ecrite par la pompe et les threads de controle, jamais par le thread audio.
#[derive(Default)]
pub(crate) struct EventQueue {
    state: Mutex<State>,
    changed: Condvar,
}

impl EventQueue {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn push(&self, event: AudioEvent) {
        let mut state = lock(&self.state);
        if state.closed {
            return;
        }
        if state.items.len() >= EVENT_BACKLOG {
            state.items.pop_front();
        }
        state.items.push_back(event);
        self.wake(state);
    }

    /// Plus rien n'arrivera ; ce qui est deja la reste lisible.
    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        self.wake(state);
    }

    fn wake(&self, mut state: std::sync::MutexGuard<'_, State>) {
        let wakers = std::mem::take(&mut state.wakers);
        drop(state);
        self.changed.notify_all();
        for waker in wakers {
            waker.wake();
        }
    }
}

/// Lecteur d'une file d'evenements du moteur (`ChannelReader<AudioEvent>`).
///
/// Lisible depuis un thread ordinaire ([`try_read`](Self::try_read), [`read`](Self::read), [`read_timeout`](Self::read_timeout)) comme depuis
/// une tache asynchrone ([`next`](Self::next)), quel que soit l'executeur : la file ne depend d'aucun. Les clones se partagent la meme file :
/// un evenement lu par l'un n'est plus vu par l'autre.
#[derive(Clone)]
pub struct AudioEventReader {
    queue: Arc<EventQueue>,
}

impl AudioEventReader {
    pub(crate) fn new(queue: Arc<EventQueue>) -> Self {
        AudioEventReader { queue }
    }

    /// Prochain evenement s'il y en a un, sans attendre.
    pub fn try_read(&self) -> Option<AudioEvent> {
        lock(&self.queue.state).items.pop_front()
    }

    /// Attend le prochain evenement. `None` : la file est fermee et videe.
    pub fn read(&self) -> Option<AudioEvent> {
        let guard = lock(&self.queue.state);
        let mut guard = self
            .queue
            .changed
            .wait_while(guard, |s| s.items.is_empty() && !s.closed)
            .unwrap_or_else(PoisonError::into_inner);
        guard.items.pop_front()
    }

    /// Attend le prochain evenement au plus `timeout`. `None` : rien n'est venu, ou la file est fermee et videe.
    pub fn read_timeout(&self, timeout: Duration) -> Option<AudioEvent> {
        let guard = lock(&self.queue.state);
        let (mut guard, _) = self
            .queue
            .changed
            .wait_timeout_while(guard, timeout, |s| s.items.is_empty() && !s.closed)
            .unwrap_or_else(PoisonError::into_inner);
        guard.items.pop_front()
    }

    /// Prochain evenement, en asynchrone. `None` : la file est fermee et videe. Abandonner le futur ne perd aucun evenement.
    pub fn next(&self) -> NextEvent<'_> {
        NextEvent { reader: self }
    }

    /// Plus rien a lire, et plus rien n'arrivera (abonnement libere ou moteur arrete).
    pub fn is_completed(&self) -> bool {
        let state = lock(&self.queue.state);
        state.closed && state.items.is_empty()
    }
}

/// Futur rendu par [`AudioEventReader::next`].
pub struct NextEvent<'a> {
    reader: &'a AudioEventReader,
}

impl Future for NextEvent<'_> {
    type Output = Option<AudioEvent>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = lock(&self.reader.queue.state);
        if let Some(event) = state.items.pop_front() {
            return Poll::Ready(Some(event));
        }
        if state.closed {
            return Poll::Ready(None);
        }
        if !state.wakers.iter().any(|w| w.will_wake(cx.waker())) {
            state.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
}
