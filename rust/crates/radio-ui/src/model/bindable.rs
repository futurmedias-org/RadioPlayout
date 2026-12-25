//! Donnees que les liaisons lisent par le nom de leurs membres.

use std::{any::Any, fmt, rc::Rc};

use super::{FromValue, Observable, ToValue};
use crate::value::Value;

/// Un objet du programme qu'une vue peut montrer. [`bindable!`](crate::bindable) l'ecrit.
pub trait Bindable: Any {
    /// Nom de sa classe C#, que citent les gabarits (`DataTemplate DataType="vm:DeckViewModel"`).
    fn type_name(&self) -> &'static str;

    /// Vrai pour sa classe, et celles dont elle herite.
    fn is_type(&self, name: &str) -> bool {
        self.type_name() == name
    }

    /// Valeur d'un membre ; `None` s'il n'existe pas.
    fn member(&self, name: &str) -> Option<Value>;

    /// Ecrit un membre. Rend faux s'il n'existe pas, ne s'ecrit pas ou refuse la valeur.
    fn assign(&self, _name: &str, _value: &Value) -> bool {
        false
    }

    /// Pour une action ([`Command`](super::Command)) : est-elle possible ? `None` pour toute autre donnee.
    fn can_execute(&self, _parameter: &Value) -> Option<bool> {
        None
    }

    /// Fait l'action si elle est possible.
    fn execute(&self, _parameter: &Value) -> bool {
        false
    }

    /// Egalite avec un autre objet, en plus de l'identite : celle d'un `record`.
    fn equals(&self, _other: &dyn Bindable) -> bool {
        false
    }

    /// Texte affiche s'il est montre sans gabarit (`ToString()`).
    fn display(&self) -> String {
        self.type_name().to_owned()
    }
}

/// Un objet partage. Deux `Data` sont egaux s'ils designent le meme, ou deux `record` egaux.
#[derive(Clone)]
pub struct Data(Rc<dyn Bindable>);

impl Data {
    pub fn new(object: Rc<impl Bindable>) -> Self {
        Self(object)
    }

    pub fn downcast<T: Bindable>(&self) -> Option<Rc<T>> {
        let object: Rc<dyn Any> = self.0.clone();
        object.downcast().ok()
    }
}

impl std::ops::Deref for Data {
    type Target = dyn Bindable;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

impl PartialEq for Data {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0.equals(&*other.0)
    }
}

impl fmt::Debug for Data {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:p}", self.type_name(), Rc::as_ptr(&self.0))
    }
}

/// Un champ qu'une liaison lit, et peut-etre ecrit.
pub trait Member {
    fn read(&self) -> Value;

    fn write(&self, _value: &Value) -> bool {
        false
    }
}

/// Un champ ordinaire ne change pas : les donnees d'une ligne, par exemple.
impl<T: ToValue> Member for T {
    fn read(&self) -> Value {
        self.to_value()
    }
}

impl<T: ToValue + FromValue + Clone + PartialEq + 'static> Member for Observable<T> {
    fn read(&self) -> Value {
        self.with(ToValue::to_value)
    }

    fn write(&self, value: &Value) -> bool {
        T::from_value(value).map(|value| self.set(value)).is_some()
    }
}

/// Compare un nom C# (`IsOnAir`) a un nom Rust (`is_on_air`).
pub fn same_name(wanted: &str, own: &str) -> bool {
    fn letters(name: &str) -> impl Iterator<Item = u8> + '_ {
        name.bytes().filter(|byte| *byte != b'_').map(|byte| byte.to_ascii_lowercase())
    }
    letters(wanted).eq(letters(own))
}

/// Donne aux liaisons les membres d'une structure. Un nom Rust `is_on_air` repond au nom C# `IsOnAir`.
///
/// - `champ` : un [`Observable`], une [`ObservableList`](crate::model::ObservableList), une [`Command`](crate::model::Command) ou une donnee fixe ;
/// - `fn methode` : une propriete calculee, refaite quand une propriete qu'elle lit change ;
/// - `fn methode = set_methode` : la meme, qu'une liaison peut aussi ecrire ;
/// - `Structure: Classe, IInterface` : ses autres noms de type, pour les gabarits ;
/// - `..champ` : un ViewModel de base, dont les membres et les noms de type s'ajoutent.
///
/// Deux objets sont egaux s'ils sont le meme, comme deux `class` en C#. `record Structure { ... }` les compare par leur contenu, avec son `PartialEq`.
#[macro_export]
macro_rules! bindable {
    (record $type:ident $($rest:tt)*) => {
        $crate::__bindable!([fn equals(&self, other: &dyn $crate::model::Bindable) -> bool {
            (other as &dyn ::std::any::Any).downcast_ref::<Self>().is_some_and(|other| self == other)
        }] $type $($rest)*);
    };
    ($type:ident $($rest:tt)*) => {
        impl PartialEq for $type {
            fn eq(&self, other: &Self) -> bool {
                ::std::ptr::eq(self, other)
            }
        }

        $crate::__bindable!([] $type $($rest)*);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __bindable {
    ([$($equals:tt)*] $type:ident $(: $($base:ident),+)? { $($members:tt)* }) => {
        impl $crate::model::Bindable for $type {
            fn type_name(&self) -> &'static str {
                stringify!($type)
            }

            $($equals)*

            fn is_type(&self, name: &str) -> bool {
                name == stringify!($type) $($(|| name == stringify!($base))+)? || $crate::__bindable_base!(self, is_type(name), false; $($members)*)
            }

            fn member(&self, name: &str) -> Option<$crate::value::Value> {
                $crate::__bindable_read!(self, name; $($members)*);
                $crate::__bindable_base!(self, member(name), None; $($members)*)
            }

            fn assign(&self, name: &str, value: &$crate::value::Value) -> bool {
                $crate::__bindable_write!(self, name, value; $($members)*);
                $crate::__bindable_base!(self, assign(name, value), false; $($members)*)
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __bindable_read {
    ($self:ident, $name:ident; ) => {};
    ($self:ident, $name:ident; .. $field:ident $(, $($rest:tt)*)?) => {
        $($crate::__bindable_read!($self, $name; $($rest)*);)?
    };
    ($self:ident, $name:ident; fn $method:ident $(= $setter:ident)? $(, $($rest:tt)*)?) => {
        if $crate::model::same_name($name, stringify!($method)) {
            return Some($crate::model::ToValue::to_value(&$self.$method()));
        }
        $($crate::__bindable_read!($self, $name; $($rest)*);)?
    };
    ($self:ident, $name:ident; $field:ident $(, $($rest:tt)*)?) => {
        if $crate::model::same_name($name, stringify!($field)) {
            return Some($crate::model::Member::read(&$self.$field));
        }
        $($crate::__bindable_read!($self, $name; $($rest)*);)?
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __bindable_write {
    ($self:ident, $name:ident, $value:ident; ) => {};
    ($self:ident, $name:ident, $value:ident; .. $field:ident $(, $($rest:tt)*)?) => {
        $($crate::__bindable_write!($self, $name, $value; $($rest)*);)?
    };
    ($self:ident, $name:ident, $value:ident; fn $method:ident = $setter:ident $(, $($rest:tt)*)?) => {
        if $crate::model::same_name($name, stringify!($method)) {
            return $crate::model::FromValue::from_value($value).map(|value| $self.$setter(value)).is_some();
        }
        $($crate::__bindable_write!($self, $name, $value; $($rest)*);)?
    };
    ($self:ident, $name:ident, $value:ident; fn $method:ident $(, $($rest:tt)*)?) => {
        $($crate::__bindable_write!($self, $name, $value; $($rest)*);)?
    };
    ($self:ident, $name:ident, $value:ident; $field:ident $(, $($rest:tt)*)?) => {
        if $crate::model::same_name($name, stringify!($field)) {
            return $crate::model::Member::write(&$self.$field, $value);
        }
        $($crate::__bindable_write!($self, $name, $value; $($rest)*);)?
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __bindable_base {
    ($self:ident, $call:ident($($argument:ident),*), $none:expr; ) => { $none };
    ($self:ident, $call:ident($($argument:ident),*), $none:expr; .. $field:ident $(, $($rest:tt)*)?) => {
        {
            use $crate::model::Bindable as _;
            $self.$field.$call($($argument),*)
        }
    };
    ($self:ident, $call:ident($($argument:ident),*), $none:expr; fn $method:ident $(= $setter:ident)? $(, $($rest:tt)*)?) => {
        $crate::__bindable_base!($self, $call($($argument),*), $none; $($($rest)*)?)
    };
    ($self:ident, $call:ident($($argument:ident),*), $none:expr; $field:ident $(, $($rest:tt)*)?) => {
        $crate::__bindable_base!($self, $call($($argument),*), $none; $($($rest)*)?)
    };
}
