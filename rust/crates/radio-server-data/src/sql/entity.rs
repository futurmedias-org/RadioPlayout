//! Entites : une structure par table, avec le nom des colonnes deduit du nom des champs (`cue_in_ms` → `CueInMs`).

use std::ops::{Deref, DerefMut};

use super::BoxFuture;
use super::connection::Session;
use super::save::SaveLog;
use super::value::{DbRow, FromDb, Value};
use crate::db_errors::DbError;

/// Une ligne d'une table. Ecrite par la macro `entity!`.
pub trait Entity: Clone + Default + Send + Sync + 'static {
    const TABLE: &'static str;
    /// Colonnes de la cle primaire.
    const KEY: &'static [&'static str];
    /// Vrai quand la base attribue la cle si elle vaut 0.
    const AUTO: bool;
    /// Colonne du jeton de concurrence.
    const CONCURRENCY: Option<&'static str>;
    /// Vrai pour une entite qui porte des lignes filles.
    const HAS_CHILDREN: bool;

    /// Toutes les colonnes, dans l'ordre de [`Entity::values`] et de [`Entity::read`].
    fn columns() -> &'static [&'static str];
    fn values(&self) -> Vec<Value>;
    fn read(row: &DbRow) -> Result<Self, DbError>;

    #[doc(hidden)]
    fn auto_id(&self) -> i64 {
        0
    }
    #[doc(hidden)]
    fn set_auto_id(&mut self, _id: i64) {}
    #[doc(hidden)]
    fn child_count(&self) -> usize {
        0
    }
    /// Station portee par un parent, pour les lignes filles du meme enregistrement.
    #[doc(hidden)]
    fn note_owner(_row: &Self, _log: &mut SaveLog) {}
    #[doc(hidden)]
    fn note(_change: Change<'_, Self>, _log: &mut SaveLog) {}
    #[doc(hidden)]
    fn insert_children<'a>(&'a mut self, _session: &'a mut Session, _log: &'a mut SaveLog) -> BoxFuture<'a, Result<(), DbError>> {
        Box::pin(async { Ok(()) })
    }
    /// Lit les lignes filles : celles toujours chargees avec le parent, ou toutes.
    #[doc(hidden)]
    fn load_children<'a>(_session: &'a mut Session, _rows: &'a mut [Self], _all: bool) -> BoxFuture<'a, Result<(), DbError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Ce qu'un enregistrement fait d'une ligne, pour les versions de synchronisation.
pub enum Change<'a, T> {
    Added(&'a T),
    Modified {
        before: &'a T,
        after: &'a T,
        columns: &'a [&'static str],
    },
    Deleted(&'a T),
}

impl<'a, T> Change<'a, T> {
    /// La ligne telle qu'elle est enregistree, ou telle qu'elle etait pour une suppression.
    pub(crate) fn row(&self) -> &'a T {
        match self {
            Change::Added(r) | Change::Deleted(r) | Change::Modified { after: r, .. } => r,
        }
    }
}

/// Une ligne lue pour etre modifiee (le suivi d'EF) : l'enregistrement n'ecrit que les colonnes changees depuis la lecture.
#[derive(Debug, Clone)]
pub struct Tracked<T> {
    original: T,
    current: T,
}

impl<T: Entity> Tracked<T> {
    /// Suit une ligne telle qu'elle est en base (`Attach`).
    pub fn new(row: T) -> Self {
        Self {
            original: row.clone(),
            current: row,
        }
    }

    /// La ligne telle qu'elle a ete lue (`OriginalValues`) : la forme a donner pour supprimer une ligne deja modifiee, son jeton de concurrence est
    /// celui de la base.
    pub fn original(&self) -> &T {
        &self.original
    }

    pub fn into_inner(self) -> T {
        self.current
    }

    /// Colonnes modifiees depuis la lecture.
    pub fn modified(&self) -> Vec<&'static str> {
        let (before, after) = (self.original.values(), self.current.values());
        T::columns()
            .iter()
            .zip(before.iter().zip(&after))
            .filter(|(_, (b, a))| b != a)
            .map(|(c, _)| *c)
            .collect()
    }

    pub(crate) fn accept(&mut self) {
        self.original = self.current.clone();
    }
}

impl<T> Deref for Tracked<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.current
    }
}

impl<T> DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.current
    }
}

/// Un champ d'entite : une colonne, ou plusieurs pour un type possede ([`PickSource`](crate::PickSource)).
pub trait Field: Sized {
    /// Colonnes d'un type possede ; vide : une seule, au nom du champ.
    const OWNED: &'static [&'static str] = &[];
    fn write(&self, values: &mut Vec<Value>);
    fn read(row: &DbRow, index: &mut usize) -> Result<Self, DbError>;
}

impl<T: FromDb + Clone + Into<Value>> Field for T {
    fn write(&self, values: &mut Vec<Value>) {
        values.push(self.clone().into());
    }

    fn read(row: &DbRow, index: &mut usize) -> Result<Self, DbError> {
        *index += 1;
        row.get(*index - 1)
    }
}

pub(crate) fn push_columns<F: Field>(names: &mut Vec<&'static str>, name: &'static str) {
    if F::OWNED.is_empty() {
        names.push(name);
    } else {
        names.extend(F::OWNED);
    }
}

/// `cue_in_ms` → `CueInMs`, a la compilation.
pub(crate) const fn column_name(snake: &str) -> ([u8; 64], usize) {
    let s = snake.as_bytes();
    let mut out = [0u8; 64];
    let (mut i, mut n, mut upper) = (0, 0, true);
    while i < s.len() {
        if s[i] == b'_' {
            upper = true;
        } else {
            out[n] = if upper { s[i].to_ascii_uppercase() } else { s[i] };
            n += 1;
            upper = false;
        }
        i += 1;
    }
    (out, n)
}

pub(crate) const fn column_str(name: &'static ([u8; 64], usize)) -> &'static str {
    match std::str::from_utf8(name.0.split_at(name.1).0) {
        Ok(s) => s,
        Err(_) => panic!("nom de colonne non ASCII"),
    }
}

macro_rules! column {
    ($field:ident) => {
        const { $crate::sql::entity::column_str(&const { $crate::sql::entity::column_name(stringify!($field)) }) }
    };
}

/// Declare une entite :
///
/// ```text
/// entity! {
///     pub struct Clock, table = "Clocks", auto = (id), sync = sync_versions::note_clock
///     {
///         pub id: i32,
///         pub updated_at_utc: DateTime = DateTime::utc_now(),
///         children { pub slots: ClockSlot by clock_id, }
///     }
/// }
/// ```
///
/// `auto` : la base attribue la cle quand elle vaut 0 ; `key` : elle est toujours donnee. `= …` est la valeur par defaut du C#. Des lignes filles
/// `always` sont chargees avec toute lecture du parent (`AutoInclude`), les autres sur demande.
macro_rules! entity {
    (
        $(#[$meta:meta])*
        pub struct $name:ident, table = $table:literal, $kind:ident = ($($key:ident),+) $(, concurrency = $token:ident)? $(, owner = $owner:path)? $(, sync = $sync:path)?
        {
            $( $(#[$fmeta:meta])* pub $field:ident : $ty:ty $(= $default:expr)?, )*
            $( children { $( $(#[$cmeta:meta])* pub $children:ident : $child:ident by $fk:ident $($always:ident)?, )+ } )?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $( $(#[$fmeta])* pub $field: $ty, )*
            $($( $(#[$cmeta])* pub $children: Vec<$child>, )+)?
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $( $field: entity!(@default $($default)?), )* $($( $children: Vec::new(), )+)? }
            }
        }

        impl $crate::sql::entity::Entity for $name {
            const TABLE: &'static str = $table;
            const KEY: &'static [&'static str] = &[$(column!($key)),+];
            const AUTO: bool = entity!(@is_auto $kind);
            const CONCURRENCY: Option<&'static str> = entity!(@token $($token)?);
            const HAS_CHILDREN: bool = entity!(@any $($($children)+)?);

            fn columns() -> &'static [&'static str] {
                static COLUMNS: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
                    let mut names = Vec::new();
                    $( $crate::sql::entity::push_columns::<$ty>(&mut names, column!($field)); )*
                    names
                });
                &COLUMNS
            }

            fn values(&self) -> Vec<$crate::sql::value::Value> {
                let mut values = Vec::with_capacity(Self::columns().len());
                $( $crate::sql::entity::Field::write(&self.$field, &mut values); )*
                values
            }

            fn read(row: &$crate::sql::value::DbRow) -> Result<Self, $crate::db_errors::DbError> {
                let mut index = 0;
                Ok(Self {
                    $( $field: $crate::sql::entity::Field::read(row, &mut index)?, )*
                    $($( $children: Vec::new(), )+)?
                })
            }

            entity!(@auto $kind $($key)+);

            $(
                fn note_owner(row: &Self, log: &mut $crate::sql::save::SaveLog) {
                    $owner(row, log);
                }
            )?

            $(
                fn note(change: $crate::sql::entity::Change<'_, Self>, log: &mut $crate::sql::save::SaveLog) {
                    $sync(change, log);
                }
            )?

            $(
                fn child_count(&self) -> usize {
                    0 $( + self.$children.iter().map(|c| 1 + $crate::sql::entity::Entity::child_count(c)).sum::<usize>() )+
                }

                fn insert_children<'a>(
                    &'a mut self,
                    session: &'a mut $crate::sql::connection::Session,
                    log: &'a mut $crate::sql::save::SaveLog,
                ) -> $crate::sql::BoxFuture<'a, Result<(), $crate::db_errors::DbError>> {
                    Box::pin(async move {
                        $(
                            for child in &mut self.$children {
                                child.$fk = self.id;
                            }
                            $crate::sql::save::insert_rows(session, &mut self.$children, log).await?;
                        )+
                        Ok(())
                    })
                }

                fn load_children<'a>(
                    session: &'a mut $crate::sql::connection::Session,
                    rows: &'a mut [Self],
                    all: bool,
                ) -> $crate::sql::BoxFuture<'a, Result<(), $crate::db_errors::DbError>> {
                    Box::pin(async move {
                        $(
                            if all || entity!(@any $($always)?) {
                                let parents: Vec<i64> = rows.iter().map(|r| r.id.into()).collect();
                                let children: Vec<$child> = $crate::sql::query::children(session, column!($fk), &parents).await?;
                                $crate::sql::query::attach(rows, children, |p| p.id.into(), |c| c.$fk.into(), |p| &mut p.$children);
                            }
                        )+
                        Ok(())
                    })
                }
            )?
        }
    };

    (@default) => { Default::default() };
    (@default $e:expr) => { $e };
    (@is_auto auto) => { true };
    (@is_auto key) => { false };
    (@token) => { None };
    (@token $t:ident) => { Some(column!($t)) };
    (@any) => { false };
    (@any $($x:ident)+) => { true };
    (@auto key $($k:ident)+) => {};
    (@auto auto $k:ident) => {
        fn auto_id(&self) -> i64 {
            self.$k.into()
        }
        fn set_auto_id(&mut self, id: i64) {
            self.$k = id as _;
        }
    };
}

/// Type possede : ses colonnes prennent le nom du champ qui le porte.
macro_rules! owned {
    (
        $(#[$meta:meta])*
        pub struct $name:ident, prefix = $prefix:literal
        {
            $( $(#[$fmeta:meta])* pub $field:ident : $ty:ty => $column:literal, )*
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Default)]
        pub struct $name {
            $( $(#[$fmeta])* pub $field: $ty, )*
        }

        impl $crate::sql::entity::Field for $name {
            const OWNED: &'static [&'static str] = &[$( concat!($prefix, "_", $column) ),*];

            fn write(&self, values: &mut Vec<$crate::sql::value::Value>) {
                $( $crate::sql::entity::Field::write(&self.$field, values); )*
            }

            fn read(row: &$crate::sql::value::DbRow, index: &mut usize) -> Result<Self, $crate::db_errors::DbError> {
                Ok(Self { $( $field: $crate::sql::entity::Field::read(row, index)?, )* })
            }
        }
    };
}
