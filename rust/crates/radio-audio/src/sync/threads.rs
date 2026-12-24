use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

/// Verrou entre threads de controle ; un abonne qui a panique en le tenant n'empoisonne pas le moteur.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Priorites de la version C#. Sous Windows elles s'appliquent au thread ; ailleurs .NET les ignore, ce crate aussi.
#[derive(Clone, Copy)]
pub(crate) enum ThreadPriority {
    Normal,
    AboveNormal,
    Highest,
}

/// Demarre un thread nomme a la priorite voulue.
pub(crate) fn spawn<T: Send + 'static>(
    name: impl Into<String>,
    priority: ThreadPriority,
    body: impl FnOnce() -> T + Send + 'static,
) -> io::Result<JoinHandle<T>> {
    Builder::new().name(name.into()).spawn(move || {
        platform::set_current_thread_priority(priority);
        body()
    })
}

/// Attend la fin d'un thread au plus `timeout` (`Thread.Join(TimeSpan)`). `Err(handle)` : il tourne encore, il est rendu a l'appelant.
pub(crate) fn join_timeout<T>(handle: JoinHandle<T>, timeout: Duration) -> Result<std::thread::Result<T>, JoinHandle<T>> {
    let limit = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= limit {
            return Err(handle);
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    Ok(handle.join())
}

struct StopSignal {
    stopped: Mutex<bool>,
    changed: Condvar,
}

/// Thread qui appelle une fonction a intervalle regulier jusqu'a ce qu'on l'arrete. Une panique de la fonction n'arrete pas la boucle.
pub(crate) struct PeriodicThread {
    signal: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl PeriodicThread {
    pub fn start(name: String, period: Duration, mut tick: impl FnMut() + Send + 'static) -> io::Result<Self> {
        let signal = Arc::new(StopSignal {
            stopped: Mutex::new(false),
            changed: Condvar::new(),
        });
        let seen = signal.clone();
        let handle = spawn(name, ThreadPriority::Normal, move || {
            loop {
                if *lock(&seen.stopped) {
                    return;
                }
                let _ = catch_unwind(AssertUnwindSafe(&mut tick)); // un abonne a panique : la boucle continue
                let guard = lock(&seen.stopped);
                let (guard, _) = seen
                    .changed
                    .wait_timeout_while(guard, period, |stopped| !*stopped)
                    .unwrap_or_else(PoisonError::into_inner);
                if *guard {
                    return;
                }
            }
        })?;
        Ok(PeriodicThread {
            signal,
            handle: Some(handle),
        })
    }
}

impl Drop for PeriodicThread {
    fn drop(&mut self) {
        *lock(&self.signal.stopped) = true;
        self.signal.changed.notify_all();
        if let Some(handle) = self.handle.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = join_timeout(handle, Duration::from_secs(1));
        }
    }
}

/// Minuterie systeme a 1 ms tant que l'objet vit (`timeBeginPeriod` sous Windows) ; sans effet ailleurs.
pub(crate) struct TimerResolution(());

impl TimerResolution {
    pub fn one_millisecond() -> Self {
        platform::begin_timer_period();
        TimerResolution(())
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        platform::end_timer_period();
    }
}

#[cfg(windows)]
mod platform {
    use super::ThreadPriority;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn timeBeginPeriod(ms: u32) -> u32;
        fn timeEndPeriod(ms: u32) -> u32;
    }

    pub fn set_current_thread_priority(priority: ThreadPriority) {
        let level = match priority {
            ThreadPriority::Normal => return,
            ThreadPriority::AboveNormal => 1,
            ThreadPriority::Highest => 2,
        };
        // SAFETY: `GetCurrentThread` rend un pseudo-descripteur toujours valide ; l'appel ne touche a aucune memoire du programme.
        unsafe { SetThreadPriority(GetCurrentThread(), level) };
    }

    pub fn begin_timer_period() {
        // SAFETY: simple appel systeme par valeur, equilibre par `end_timer_period` au `drop` de `TimerResolution`.
        unsafe { timeBeginPeriod(1) };
    }

    pub fn end_timer_period() {
        // SAFETY: simple appel systeme par valeur, apres un `begin_timer_period`.
        unsafe { timeEndPeriod(1) };
    }
}

#[cfg(not(windows))]
mod platform {
    use super::ThreadPriority;

    pub fn set_current_thread_priority(priority: ThreadPriority) {
        match priority {
            ThreadPriority::Normal | ThreadPriority::AboveNormal | ThreadPriority::Highest => {}
        }
    }

    pub fn begin_timer_period() {}

    pub fn end_timer_period() {}
}
