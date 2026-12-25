//! Passage entre les types du programme et les valeurs des liaisons.

use std::rc::Rc;

use super::{Bindable, Data};
use crate::value::Value;

/// Ce qu'une liaison peut lire.
pub trait ToValue {
    fn to_value(&self) -> Value;
}

/// Ce qu'une liaison dans les deux sens peut ecrire. `None` : la valeur ne convient pas, et la propriete garde la sienne.
pub trait FromValue: Sized {
    fn from_value(value: &Value) -> Option<Self>;
}

impl ToValue for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl FromValue for Value {
    fn from_value(value: &Value) -> Option<Self> {
        Some(value.clone())
    }
}

impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}

impl FromValue for bool {
    fn from_value(value: &Value) -> Option<Self> {
        value.as_bool()
    }
}

macro_rules! integers {
    ($($kind:ty),*) => {$(
        impl ToValue for $kind {
            fn to_value(&self) -> Value {
                i64::try_from(*self).map_or(Value::Null, Value::Int)
            }
        }

        impl FromValue for $kind {
            fn from_value(value: &Value) -> Option<Self> {
                match value {
                    Value::Int(number) => Self::try_from(*number).ok(),
                    Value::Double(number) if number.is_finite() => Self::try_from(number.round_ties_even() as i64).ok(),
                    Value::Text(text) => text.trim().parse().ok(),
                    _ => None,
                }
            }
        }
    )*};
}

integers!(i8, i16, i32, i64, u8, u16, u32, u64, usize);

macro_rules! numbers {
    ($($kind:ty),*) => {$(
        impl ToValue for $kind {
            fn to_value(&self) -> Value {
                Value::Double((*self).into())
            }
        }

        impl FromValue for $kind {
            fn from_value(value: &Value) -> Option<Self> {
                match value {
                    Value::Text(text) => text.trim().replace(',', ".").parse().ok(),
                    _ => value.as_double().map(|number| number as $kind),
                }
            }
        }
    )*};
}

numbers!(f32, f64);

impl ToValue for str {
    fn to_value(&self) -> Value {
        Value::text(self)
    }
}

impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::text(self)
    }
}

impl FromValue for String {
    /// Un texte absent est vide : `string` ne distingue les deux qu'avec `string?`, traduit par `Option<String>`.
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Null => Some(Self::new()),
            Value::Text(text) => Some(text.to_string()),
            _ => None,
        }
    }
}

impl ToValue for Rc<str> {
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl FromValue for Rc<str> {
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Null => Some("".into()),
            Value::Text(text) => Some(text.clone()),
            _ => None,
        }
    }
}

impl ToValue for Rc<[u8]> {
    fn to_value(&self) -> Value {
        Value::Bytes(self.clone())
    }
}

impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null, ToValue::to_value)
    }
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(value: &Value) -> Option<Self> {
        if value.is_null() {
            return Some(None);
        }
        T::from_value(value).map(Some)
    }
}

impl<T: ToValue> ToValue for Vec<T> {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: ToValue + ?Sized> ToValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: Bindable> ToValue for Rc<T> {
    fn to_value(&self) -> Value {
        Value::Data(Data::new(self.clone()))
    }
}

impl<T: Bindable> FromValue for Rc<T> {
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Data(data) => data.downcast(),
            _ => None,
        }
    }
}

impl ToValue for Data {
    fn to_value(&self) -> Value {
        Value::Data(self.clone())
    }
}

impl FromValue for Data {
    fn from_value(value: &Value) -> Option<Self> {
        match value {
            Value::Data(data) => Some(data.clone()),
            _ => None,
        }
    }
}

/// Expose une enumeration sans donnees par le nom de ses variantes, comme `ToString()` et `x:Static` en C#.
///
/// ```
/// radio_ui::bindable_enum! {
///     #[derive(Debug, Clone, Copy, PartialEq, Eq)]
///     pub enum PlayoutMode { Auto, LiveAssist }
/// }
/// assert_eq!(PlayoutMode::ALL.len(), 2);
/// ```
#[macro_export]
macro_rules! bindable_enum {
    ($(#[$attribute:meta])* $access:vis enum $name:ident { $($(#[$inner:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$attribute])*
        $access enum $name { $($(#[$inner])* $variant),+ }
        $crate::bindable_enum!($name { $($variant),+ });

        impl $name {
            /// Variantes, dans l'ordre de leur declaration.
            #[allow(dead_code)]
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];
        }
    };
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        impl $crate::model::ToValue for $name {
            fn to_value(&self) -> $crate::value::Value {
                $crate::value::Value::text(match self { $(Self::$variant => stringify!($variant)),+ })
            }
        }

        impl $crate::model::FromValue for $name {
            fn from_value(value: &$crate::value::Value) -> Option<Self> {
                match value.as_text()? {
                    $(stringify!($variant) => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
