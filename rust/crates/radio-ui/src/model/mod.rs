//! ViewModels : ce qu'un ecran lit et modifie.
//!
//! Un ViewModel est une structure ordinaire, tenue par un `Rc`. Ses proprietes sont des [`Observable`], ses listes des [`ObservableList`], ses actions
//! des [`Command`] ; [`bindable!`](crate::bindable) donne aux liaisons les noms de ses membres. `ARCHITECTURE.md` montre comment traduire une classe de
//! CommunityToolkit.Mvvm.
//!
//! Tout vit sur le fil de l'interface. Une tache de fond n'y touche pas : elle envoie du travail par [`Dispatcher`].

mod bindable;
mod command;
mod convert;
mod dispatcher;
mod list;
mod observable;

pub use bindable::{Bindable, Data, Member, same_name};
pub use command::Command;
pub use convert::{FromValue, ToValue};
pub use dispatcher::{Dispatcher, Remote, Timer, delay};
pub use list::{ListChange, ObservableList};
pub(crate) use observable::run_watches;
pub use observable::{Observable, Subscription, Trigger, Watch, watch};
