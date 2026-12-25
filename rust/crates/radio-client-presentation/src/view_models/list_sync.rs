//! Mises a jour d'une liste affichee par retraits et insertions : la ligne choisie et le defilement restent.

use std::{collections::HashSet, rc::Rc};

use radio_ui::model::ObservableList;

fn address<T>(item: &Rc<T>) -> usize {
    Rc::as_ptr(item) as usize
}

fn remove_strangers<T: 'static>(list: &ObservableList<Rc<T>>, wanted: &[Rc<T>]) {
    let keep: HashSet<usize> = wanted.iter().map(address).collect();
    for index in (0..list.len()).rev() {
        if list.get(index).is_some_and(|item| !keep.contains(&address(&item))) {
            list.remove(index);
        }
    }
}

fn is_at<T: 'static>(list: &ObservableList<Rc<T>>, index: usize, item: &Rc<T>) -> bool {
    list.with(|items| items.get(index).is_some_and(|there| Rc::ptr_eq(there, item)))
}

/// Les deux listes suivent le meme ordre : apres les retraits, il ne reste qu'a inserer ce qui manque a sa place.
pub(crate) fn sync_ordered<T: 'static>(list: &ObservableList<Rc<T>>, wanted: &[Rc<T>]) {
    remove_strangers(list, wanted);
    for (index, item) in wanted.iter().enumerate() {
        if !is_at(list, index, item) {
            list.insert(index.min(list.len()), item.clone());
        }
    }
}

/// Comme [`sync_ordered`], quand des lignes gardees ont pu changer de place.
pub(crate) fn sync_in_place<T: 'static>(list: &ObservableList<Rc<T>>, wanted: &[Rc<T>]) {
    remove_strangers(list, wanted);
    for (index, item) in wanted.iter().enumerate() {
        if is_at(list, index, item) {
            continue;
        }
        let from = list.with(|items| {
            items
                .iter()
                .skip(index + 1)
                .position(|there| Rc::ptr_eq(there, item))
                .map(|at| index + 1 + at)
        });
        match from {
            Some(from) => list.move_item(from, index),
            None => list.insert(index.min(list.len()), item.clone()),
        }
    }
    while list.len() > wanted.len() {
        list.remove(list.len() - 1);
    }
}
