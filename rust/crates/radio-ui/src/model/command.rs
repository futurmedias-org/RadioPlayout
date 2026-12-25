//! Actions (`[RelayCommand]`).

use std::{
    cell::RefCell,
    fmt,
    rc::{Rc, Weak},
};

use super::{Bindable, Dispatcher, FromValue, Observable, ToValue};
use crate::{
    reactive::{self, Signal},
    value::Value,
};

type Execute = Rc<dyn Fn(&Value)>;
type CanExecute = Rc<dyn Fn(&Value) -> bool>;

struct Core {
    execute: Execute,
    can: RefCell<Option<CanExecute>>,
    signal: Signal,
    is_running: Observable<bool>,
}

/// Une action qu'un bouton, un menu ou un raccourci declenche. Le bouton est grise tant que `when` repond faux ; il suit seul les proprietes que
/// cette condition lit, sans `NotifyCanExecuteChangedFor`.
#[derive(Clone)]
pub struct Command(Rc<Core>);

/// L'action telle que les liaisons la voient : deux lectures du meme champ donnent le meme objet.
impl Bindable for Core {
    fn type_name(&self) -> &'static str {
        "RelayCommand"
    }

    fn member(&self, name: &str) -> Option<Value> {
        (name == "IsRunning").then(|| self.is_running.get().to_value())
    }

    fn can_execute(&self, parameter: &Value) -> Option<bool> {
        self.signal.track();
        let can = self.can.borrow().clone();
        Some(!self.is_running.get() && can.is_none_or(|can| can(parameter)))
    }

    fn execute(&self, parameter: &Value) -> bool {
        reactive::untracked(|| {
            let is_possible = self.can_execute(parameter) == Some(true);
            if is_possible {
                (self.execute)(parameter);
            }
            is_possible
        })
    }
}

impl Command {
    /// Action sans parametre d'un ViewModel, qu'elle ne retient pas en memoire.
    pub fn new<V: 'static>(target: &Weak<V>, execute: impl Fn(&V) + 'static) -> Self {
        let target = target.clone();
        Self::from_fn(move |_| {
            if let Some(target) = target.upgrade() {
                execute(&target);
            }
        })
    }

    /// Action qui recoit le `CommandParameter`. Un parametre d'un autre type la grise, comme `RelayCommand<T>`.
    pub fn with<V: 'static, T: FromValue + 'static>(target: &Weak<V>, execute: impl Fn(&V, T) + 'static) -> Self {
        let target = target.clone();
        let command = Self::from_fn(move |parameter| {
            if let Some((target, parameter)) = target.upgrade().zip(T::from_value(parameter)) {
                execute(&target, parameter);
            }
        });
        command.0.can.replace(Some(Rc::new(|parameter| T::from_value(parameter).is_some())));
        command
    }

    /// Action asynchrone, grisee pendant qu'elle dure (`AsyncRelayCommand`). Son avancement est dans `IsRunning`.
    pub fn future<V: 'static, F: Future<Output = ()> + 'static>(target: &Weak<V>, execute: impl Fn(Rc<V>) -> F + 'static) -> Self {
        Self::future_with(target, move |target, _: Value| execute(target))
    }

    /// Action asynchrone qui recoit le `CommandParameter`.
    pub fn future_with<V, T, F>(target: &Weak<V>, execute: impl Fn(Rc<V>, T) -> F + 'static) -> Self
    where
        V: 'static,
        T: FromValue + 'static,
        F: Future<Output = ()> + 'static,
    {
        let target = target.clone();
        Self(Rc::new_cyclic(|core: &Weak<Core>| {
            let core = core.clone();
            Core {
                execute: Rc::new(move |parameter| {
                    let Some(((target, parameter), core)) = target.upgrade().zip(T::from_value(parameter)).zip(core.upgrade()) else {
                        return;
                    };
                    core.is_running.set(true);
                    let work = execute(target, parameter);
                    Dispatcher::spawn(async move {
                        // Rendu meme si l'action est abandonnee.
                        let _running = Running(core);
                        work.await;
                    });
                }),
                can: RefCell::new(Some(Rc::new(|parameter| T::from_value(parameter).is_some()))),
                signal: Signal::default(),
                is_running: Observable::new(false),
            }
        }))
    }

    /// Action libre, qui n'appartient pas a un ViewModel.
    pub fn from_fn(execute: impl Fn(&Value) + 'static) -> Self {
        Self(Rc::new(Core {
            execute: Rc::new(execute),
            can: RefCell::new(None),
            signal: Signal::default(),
            is_running: Observable::new(false),
        }))
    }

    /// Condition de l'action (`CanExecute = nameof(...)`).
    #[must_use]
    pub fn when<V: 'static>(self, target: &Weak<V>, can: impl Fn(&V) -> bool + 'static) -> Self {
        self.when_with(target, move |target, _: Value| can(target))
    }

    /// Condition qui depend du parametre.
    #[must_use]
    pub fn when_with<V: 'static, T: FromValue + 'static>(self, target: &Weak<V>, can: impl Fn(&V, T) -> bool + 'static) -> Self {
        let target = target.clone();
        let before = self.0.can.take();
        self.0.can.replace(Some(Rc::new(move |parameter| {
            before.as_ref().is_none_or(|before| before(parameter))
                && target
                    .upgrade()
                    .zip(T::from_value(parameter))
                    .is_some_and(|(target, parameter)| can(&target, parameter))
        })));
        self
    }

    pub fn can_execute(&self, parameter: &Value) -> bool {
        Bindable::can_execute(&*self.0, parameter) == Some(true)
    }

    /// Fait l'action si elle est possible. Rend faux sinon.
    pub fn execute(&self, parameter: &Value) -> bool {
        Bindable::execute(&*self.0, parameter)
    }

    pub fn is_running(&self) -> bool {
        self.0.is_running.get()
    }

    /// La condition depend d'un etat qui n'est pas observable, et il a change.
    pub fn notify_can_execute_changed(&self) {
        self.0.signal.notify();
    }
}

/// Rend une action asynchrone a nouveau possible.
struct Running(Rc<Core>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.is_running.set(false);
    }
}

impl ToValue for Command {
    fn to_value(&self) -> Value {
        self.0.to_value()
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Command")
    }
}
