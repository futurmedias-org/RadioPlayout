//! Allers-retours entre le fil de l'interface et les autres : il ne les attend jamais.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc, LazyLock, Mutex, PoisonError,
        mpsc::{Sender, channel},
    },
    task::{Context, Waker},
};

use futures_util::future::{AbortHandle, abortable};
use radio_client_core::{Error, Result, spawn};
use radio_ui::model::{Dispatcher, Remote};

use super::Answer;

type AnyHandler = Rc<dyn Fn(Box<dyn std::any::Any>)>;

thread_local! {
    static INBOXES: RefCell<(u64, HashMap<u64, AnyHandler>)> = RefCell::default();
}

/// Boite aux lettres d'un objet de l'interface : un autre fil y depose par [`sender`](Self::sender), l'objet recoit sur le sien. La lacher la ferme.
#[derive(Debug)]
pub struct Inbox<T> {
    id: u64,
    remote: Remote,
    _message: std::marker::PhantomData<fn(T)>,
}

impl<T: Send + 'static> Inbox<T> {
    pub fn new(receive: impl Fn(T) + 'static) -> Self {
        let handler: AnyHandler = Rc::new(move |message| {
            if let Ok(message) = message.downcast::<T>() {
                receive(*message);
            }
        });
        let id = INBOXES.with_borrow_mut(|(next, inboxes)| {
            *next += 1;
            inboxes.insert(*next, handler);
            *next
        });
        Self {
            id,
            remote: Dispatcher::remote(),
            _message: std::marker::PhantomData,
        }
    }

    /// Ce que l'autre fil appelle. Il revient tout de suite.
    pub fn sender(&self) -> impl Fn(T) + Send + Sync + Clone + 'static {
        let (id, remote) = (self.id, self.remote.clone());
        move |message| {
            remote.post(move || {
                let handler = INBOXES.with_borrow(|(_, inboxes)| inboxes.get(&id).cloned());
                if let Some(handler) = handler {
                    handler(Box::new(message));
                }
            });
        }
    }
}

impl<T> Drop for Inbox<T> {
    fn drop(&mut self) {
        let removed = INBOXES.try_with(|inboxes| inboxes.try_borrow_mut().ok()?.1.remove(&self.id));
        drop(removed);
    }
}

/// Annule le travail avec le futur qui l'attend.
struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Fait un appel sur les fils du reseau et l'attend depuis celui de l'interface, sans le bloquer. Lacher l'attente annule l'appel.
pub async fn background<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
    off_thread(work).await.unwrap_or_else(cancelled)
}

/// Comme [`background`], pour un travail qui ne peut pas echouer. `None` s'il a ete interrompu.
pub async fn off_thread<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Option<T> {
    let (work, handle) = abortable(work);
    let _guard = AbortOnDrop(handle);
    spawn(work).join().await?.ok()
}

/// Lit ou ecrit un fichier hors du fil de l'interface et hors de ceux du reseau.
pub async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    off_thread(async move { tokio::task::spawn_blocking(work).await.ok() })
        .await
        .flatten()
}

fn cancelled<T>() -> Result<T> {
    Err(Error::InvalidOperation("Opération annulée.".to_owned()))
}

/// Lance une tache asynchrone comme un appel C# non attendu : elle commence sur place et ne rend la main qu'a sa premiere attente.
pub fn start(future: impl Future<Output = ()> + 'static) {
    let mut future = Box::pin(future);
    if future.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending() {
        // Reprise au prochain tour, qui rend a la tache son vrai reveil.
        Dispatcher::spawn(future);
    }
}

/// Un fil qui execute des ordres un par un, dans l'ordre ou ils ont ete donnes : pour ce qui peut attendre un verrou du moteur ou un fichier.
#[derive(Debug, Clone)]
pub struct Worker(Option<Sender<Write>>);

impl Worker {
    /// Le fil s'arrete quand plus personne ne tient le `Worker`.
    pub fn new(name: &str) -> Self {
        let (orders, received) = channel::<Write>();
        let work = move || {
            for order in received {
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(order)).is_err() {
                    tracing::error!("Ordre interrompu");
                }
            }
        };
        let started = std::thread::Builder::new().name(name.to_owned()).spawn(work);
        if let Err(error) = &started {
            tracing::error!("Fil {name} : {error}");
        }
        Self(started.is_ok().then_some(orders))
    }

    /// L'ordre part tout de suite ; la reponse s'attend, ou se lache. `None` : il n'a pas pu etre execute.
    pub fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Answer<Option<T>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let order: Write = Box::new(move || {
            // L'ordre est fait meme si plus personne n'attend sa reponse.
            let _ = reply.send(work());
        });
        let refused = match &self.0 {
            Some(orders) => orders.send(order).err().map(|e| e.0),
            None => Some(order),
        };
        if let Some(order) = refused {
            order();
        }
        Box::pin(async move { answer.await.ok() })
    }
}

type Write = Box<dyn FnOnce() + Send>;

/// Un seul fil d'ecriture : deux enregistrements d'un meme fichier gardent leur ordre.
static DISK: LazyLock<Option<Mutex<Sender<Write>>>> = LazyLock::new(|| {
    let (sender, receiver) = channel::<Write>();
    std::thread::Builder::new()
        .name("ecritures".to_owned())
        .spawn(move || {
            for write in receiver {
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(write));
                if done.is_err() {
                    tracing::error!("Écriture interrompue");
                }
            }
        })
        .ok()
        .map(|_| Mutex::new(sender))
});

/// Met une ecriture en file. Elle se fait sur le fil d'ecriture, apres les precedentes.
pub fn write_to_disk(write: impl FnOnce() + Send + 'static) {
    let write: Write = Box::new(write);
    let refused = match &*DISK {
        Some(disk) => disk.lock().unwrap_or_else(PoisonError::into_inner).send(write).err().map(|e| e.0),
        None => Some(write),
    };
    if let Some(write) = refused {
        write();
    }
}

/// Attend que tout soit ecrit : a la fermeture du poste, et dans les tests.
pub fn flush_disk() {
    let done = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let signal = done.clone();
    write_to_disk(move || {
        *signal.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        signal.1.notify_all();
    });
    let mut written = done.0.lock().unwrap_or_else(PoisonError::into_inner);
    while !*written {
        written = done.1.wait(written).unwrap_or_else(PoisonError::into_inner);
    }
}
