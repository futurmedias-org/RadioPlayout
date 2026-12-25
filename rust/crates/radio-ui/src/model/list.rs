//! Listes observables (`ObservableCollection`).

use std::{
    cell::{Ref, RefCell},
    fmt,
    rc::Rc,
};

use super::{
    ToValue,
    observable::{Handlers, Subscription},
};
use crate::{reactive::Signal, value::Value};

/// Changement d'une liste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListChange {
    Inserted { index: usize, count: usize },
    Removed { index: usize, count: usize },
    Moved { from: usize, to: usize },
    Replaced { index: usize },
    Reset,
}

/// Une liste dont les vues suivent les changements. Seuls les elements ajoutes, retires ou deplaces changent a l'ecran : les autres gardent leur
/// conteneur, avec sa selection et son defilement.
pub struct ObservableList<T> {
    items: RefCell<Vec<T>>,
    /// La liste telle que les liaisons la lisent, jusqu'au prochain changement.
    values: RefCell<Option<Rc<[Value]>>>,
    signal: Signal,
    handlers: Handlers<ListChange>,
}

impl<T> Default for ObservableList<T> {
    fn default() -> Self {
        Self {
            items: RefCell::default(),
            values: RefCell::default(),
            signal: Signal::default(),
            handlers: Handlers::default(),
        }
    }
}

impl<T: Clone + 'static> ObservableList<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    pub fn get(&self, index: usize) -> Option<T> {
        self.read().get(index).cloned()
    }

    /// Copie de la liste, que l'on peut parcourir en la changeant.
    pub fn to_vec(&self) -> Vec<T> {
        self.read().clone()
    }

    /// Lit la liste sans la copier. `read` ne doit pas la changer.
    pub fn with<R>(&self, read: impl FnOnce(&[T]) -> R) -> R {
        read(&self.read())
    }

    /// Longueur, sans la suivre.
    fn count(&self) -> usize {
        self.items.borrow().len()
    }

    fn read(&self) -> Ref<'_, Vec<T>> {
        self.signal.track();
        self.items.borrow()
    }

    fn change<R>(&self, what: ListChange, change: impl FnOnce(&mut Vec<T>) -> R) -> R {
        let result = change(&mut self.items.borrow_mut());
        self.values.take();
        self.signal.notify();
        self.handlers.call(&what);
        result
    }

    pub fn push(&self, item: T) {
        self.insert(self.count(), item);
    }

    /// # Panics
    /// Si `index` depasse la longueur de la liste, comme `Vec::insert`.
    pub fn insert(&self, index: usize, item: T) {
        self.change(ListChange::Inserted { index, count: 1 }, |items| items.insert(index, item));
    }

    pub fn extend(&self, added: impl IntoIterator<Item = T>) {
        let added: Vec<T> = added.into_iter().collect();
        if !added.is_empty() {
            let index = self.count();
            let count = added.len();
            self.change(ListChange::Inserted { index, count }, |items| items.extend(added));
        }
    }

    /// Retire un element ; `None` s'il n'y en a pas a ce rang.
    pub fn remove(&self, index: usize) -> Option<T> {
        (index < self.count()).then(|| self.change(ListChange::Removed { index, count: 1 }, |items| items.remove(index)))
    }

    /// Retire ce qui ne remplit pas une condition.
    pub fn retain(&self, keep: impl Fn(&T) -> bool) {
        for index in (0..self.count()).rev() {
            let kept = self.items.borrow().get(index).is_none_or(&keep);
            if !kept {
                self.remove(index);
            }
        }
    }

    /// Deplace un element ; sans effet si l'un des rangs n'existe pas.
    pub fn move_item(&self, from: usize, to: usize) {
        let length = self.count();
        if from != to && from < length && to < length {
            self.change(ListChange::Moved { from, to }, |items| {
                let item = items.remove(from);
                items.insert(to, item);
            });
        }
    }

    /// Remplace un element ; sans effet s'il n'existe pas.
    pub fn set(&self, index: usize, item: T) {
        if index < self.count() {
            self.change(ListChange::Replaced { index }, |items| items[index] = item);
        }
    }

    pub fn clear(&self) {
        if !self.items.borrow().is_empty() {
            self.change(ListChange::Reset, Vec::clear);
        }
    }

    /// Remplace tout le contenu en un seul changement.
    pub fn replace_all(&self, new: impl IntoIterator<Item = T>) {
        let new: Vec<T> = new.into_iter().collect();
        self.change(ListChange::Reset, |items| *items = new);
    }

    /// `CollectionChanged += ...`.
    pub fn subscribe(&self, handler: impl Fn(&ListChange) + 'static) -> Subscription {
        self.handlers.subscribe(handler)
    }
}

impl<T: PartialEq + Clone + 'static> ObservableList<T> {
    pub fn index_of(&self, item: &T) -> Option<usize> {
        self.read().iter().position(|other| other == item)
    }
}

impl<T: Clone + 'static> FromIterator<T> for ObservableList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        Self {
            items: RefCell::new(items.into_iter().collect()),
            ..Self::default()
        }
    }
}

impl<T: ToValue> ToValue for ObservableList<T> {
    fn to_value(&self) -> Value {
        self.signal.track();
        let values = self.values.borrow().clone();
        let values = values.unwrap_or_else(|| {
            let values: Rc<[Value]> = self.items.borrow().iter().map(ToValue::to_value).collect();
            self.values.replace(Some(values.clone()));
            values
        });
        Value::List(values)
    }
}

impl<T: fmt::Debug> fmt::Debug for ObservableList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.items.borrow().fmt(f)
    }
}
