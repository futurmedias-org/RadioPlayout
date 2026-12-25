//! Valeurs passées à la base et relues d'elle, écrites comme le font EF Core et ses fournisseurs :
//!
//! | C# | MariaDB | SQLite |
//! |---|---|---|
//! | `bool` | `tinyint(1)` | `INTEGER` 0 / 1 |
//! | énumération | `int` | `INTEGER` |
//! | `DateTime` | `datetime(6)`, tronqué à la microseconde | `TEXT` « aaaa-mm-jj hh:mm:ss.fffffff », sans zéros de fin |
//! | `DateOnly` | `date` | `TEXT` « aaaa-mm-jj » |
//! | `Guid` | `char(36)` en minuscules | `TEXT` en majuscules |
//! | `float`, `double` | `float`, `double` | `REAL` |
//! | `byte[]` | `longblob` | `BLOB` |
//!
//! Une date relue a le genre « non précisé », comme en C# : ni l'un ni l'autre des deux fournisseurs ne garde le genre.

use chrono::{NaiveDate, NaiveDateTime, Timelike};
use radio_contracts::time::{DateTime, DateTimeKind, parse_date};
use radio_contracts::{ClockSlotKind, EncoderSignalSource, ItemKind, MetadataMode, StreamCodec, StreamServerKind, UserRole};
use sqlx::mysql::MySqlArguments;
use sqlx::sqlite::SqliteArguments;
use sqlx::{Arguments, MySql, Row, Sqlite, ValueRef};
use uuid::Uuid;

use crate::alert_entities::AlertSeverity;
use crate::db_errors::DbError;

/// Une valeur d'une colonne ou d'un paramètre.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f32),
    Double(f64),
    Text(String),
    Bytes(Vec<u8>),
    DateTime(DateTime),
    Date(NaiveDate),
    Guid(Uuid),
    /// Liste d'un `IN ?` : voir [`list`].
    List(Vec<Value>),
}

/// Valeurs d'un `IN ?` : le point d'interrogation devient autant de paramètres qu'il y a de valeurs. Une liste vide ne contient rien (`NOT IN ?` est alors vrai).
///
/// ```
/// use radio_server_data::{list, params};
/// let ids = [3_i64, 5];
/// let p = params![7, list(&ids)]; // WHERE `StationId` = ? AND `Id` IN ?
/// assert_eq!(p.len(), 2);
/// ```
pub fn list<T: Into<Value>>(values: impl IntoIterator<Item = T>) -> Value {
    Value::List(values.into_iter().map(Into::into).collect())
}

/// Paramètres d'une requête, dans l'ordre des `?`.
#[macro_export]
macro_rules! params {
    ($($value:expr),* $(,)?) => { ::std::vec![$( $crate::Value::from($value) ),*] };
}

macro_rules! from_values {
    ($($t:ty => |$v:ident| $e:expr;)*) => {$(
        impl From<$t> for Value {
            fn from($v: $t) -> Self {
                $e
            }
        }
        impl From<&$t> for Value {
            fn from(v: &$t) -> Self {
                Value::from(v.clone())
            }
        }
    )*};
}

from_values! {
    bool => |v| Value::Bool(v);
    i32 => |v| Value::Int(v.into());
    u32 => |v| Value::Int(v.into());
    i64 => |v| Value::Int(v);
    f32 => |v| Value::Float(v);
    f64 => |v| Value::Double(v);
    String => |v| Value::Text(v);
    Vec<u8> => |v| Value::Bytes(v);
    DateTime => |v| Value::DateTime(v);
    NaiveDate => |v| Value::Date(v);
    Uuid => |v| Value::Guid(v);
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Text(v.to_owned())
    }
}

impl From<&&str> for Value {
    fn from(v: &&str) -> Self {
        Value::Text((*v).to_owned())
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map_or(Value::Null, Into::into)
    }
}

/// Date telle que Microsoft.Data.Sqlite l'écrit.
pub(crate) fn sqlite_date_time(value: DateTime) -> String {
    let naive = value.naive();
    let mut text = naive.format("%Y-%m-%d %H:%M:%S").to_string();
    let ticks = naive.nanosecond() / 100;
    if ticks > 0 {
        text.push('.');
        text.push_str(format!("{ticks:07}").trim_end_matches('0'));
    }
    text
}

impl Value {
    pub(crate) fn bind_mysql(&self, args: &mut MySqlArguments) -> Result<(), sqlx::error::BoxDynError> {
        match self {
            Value::Null => args.add(None::<i64>),
            Value::Bool(v) => args.add(*v),
            Value::Int(v) => args.add(*v),
            Value::Float(v) => args.add(*v),
            Value::Double(v) => args.add(*v),
            Value::Text(v) => args.add(v.as_str()),
            Value::Bytes(v) => args.add(v.as_slice()),
            // Tronquée à la microseconde, comme MySqlConnector ; le pilote arrondirait sinon à sa façon.
            Value::DateTime(v) => {
                let naive = v.naive();
                args.add(naive.with_nanosecond(naive.nanosecond() / 1000 * 1000).unwrap_or(naive))
            }
            Value::Date(v) => args.add(*v),
            Value::Guid(v) => args.add(v.hyphenated().to_string()),
            Value::List(_) => Err("liste hors d'un IN ?".into()),
        }
    }

    pub(crate) fn bind_sqlite(&self, args: &mut SqliteArguments) -> Result<(), sqlx::error::BoxDynError> {
        match self {
            Value::Null => args.add(None::<i64>),
            Value::Bool(v) => args.add(i64::from(*v)),
            Value::Int(v) => args.add(*v),
            Value::Float(v) => args.add(f64::from(*v)),
            Value::Double(v) => args.add(*v),
            Value::Text(v) => args.add(v.clone()),
            Value::Bytes(v) => args.add(v.clone()),
            Value::DateTime(v) => args.add(sqlite_date_time(*v)),
            Value::Date(v) => args.add(v.format("%Y-%m-%d").to_string()),
            Value::Guid(v) => args.add(v.hyphenated().to_string().to_uppercase()),
            Value::List(_) => Err("liste hors d'un IN ?".into()),
        }
    }
}

/// Une ligne rendue par la base.
pub enum DbRow {
    MySql(sqlx::mysql::MySqlRow),
    Sqlite(sqlx::sqlite::SqliteRow),
}

impl DbRow {
    pub fn len(&self) -> usize {
        match self {
            DbRow::MySql(r) => r.len(),
            DbRow::Sqlite(r) => r.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Colonne `index` (à partir de 0).
    pub fn get<T: FromDb>(&self, index: usize) -> Result<T, DbError> {
        let null = match self {
            DbRow::MySql(r) => r.try_get_raw(index).map(|v| v.is_null()),
            DbRow::Sqlite(r) => r.try_get_raw(index).map(|v| v.is_null()),
        }
        .map_err(DbError::Query)?;
        if null {
            T::from_null()
        } else {
            T::from_db(Cell { row: self, index })
        }
    }
}

/// Une valeur non nulle d'une ligne.
#[derive(Clone, Copy)]
pub struct Cell<'r> {
    row: &'r DbRow,
    index: usize,
}

impl<'r> Cell<'r> {
    fn read<T>(self) -> Result<T, DbError>
    where
        T: sqlx::Decode<'r, MySql> + sqlx::Decode<'r, Sqlite>,
    {
        match self.row {
            DbRow::MySql(r) => r.try_get_unchecked(self.index),
            DbRow::Sqlite(r) => r.try_get_unchecked(self.index),
        }
        .map_err(DbError::Query)
    }

    fn bad(self, what: &str) -> DbError {
        DbError::Query(sqlx::Error::ColumnDecode {
            index: self.index.to_string(),
            source: format!("valeur illisible : {what}").into(),
        })
    }

    fn date_time(self) -> Result<DateTime, DbError> {
        if let DbRow::MySql(_) = self.row {
            return self.read::<NaiveDateTime>().map(|v| DateTime::new(v, DateTimeKind::Unspecified));
        }
        let text: &str = self.read()?;
        DateTime::parse(&text.replacen(' ', "T", 1))
            .map(|v| v.with_kind(DateTimeKind::Unspecified))
            .ok_or_else(|| self.bad("date"))
    }

    fn date(self) -> Result<NaiveDate, DbError> {
        if let DbRow::MySql(_) = self.row {
            return self.read();
        }
        let text: &str = self.read()?;
        text.get(..10).and_then(parse_date).ok_or_else(|| self.bad("jour"))
    }
}

/// Ce qui se relit d'une colonne.
pub trait FromDb: Sized {
    fn from_db(cell: Cell<'_>) -> Result<Self, DbError>;

    /// `NULL` là où une valeur est attendue : une erreur, comme en C#.
    fn from_null() -> Result<Self, DbError> {
        Err(DbError::Query(sqlx::Error::Decode(
            "NULL dans une colonne qui n'en admet pas".into(),
        )))
    }
}

impl<T: FromDb> FromDb for Option<T> {
    fn from_db(cell: Cell<'_>) -> Result<Self, DbError> {
        T::from_db(cell).map(Some)
    }

    fn from_null() -> Result<Self, DbError> {
        Ok(None)
    }
}

macro_rules! from_db {
    ($($t:ty => |$c:ident| $e:expr;)*) => {$(
        impl FromDb for $t {
            fn from_db($c: Cell<'_>) -> Result<Self, DbError> {
                $e
            }
        }
    )*};
}

from_db! {
    bool => |c| c.read::<i64>().map(|v| v != 0);
    i32 => |c| c.read::<i64>().and_then(|v| i32::try_from(v).map_err(|_| c.bad("entier de 32 bits")));
    i64 => |c| c.read();
    // Une colonne `float` relue du protocole binaire garde ses 32 bits ; SQLite rend un nombre double.
    f32 => |c| match c.row { DbRow::MySql(_) => c.read::<f32>(), DbRow::Sqlite(_) => c.read::<f64>().map(|v| v as f32) };
    f64 => |c| c.read();
    String => |c| c.read();
    Vec<u8> => |c| c.read::<&[u8]>().map(<[u8]>::to_vec);
    DateTime => |c| c.date_time();
    NaiveDate => |c| c.date();
    Uuid => |c| c.read::<&str>().and_then(|v| Uuid::parse_str(v).map_err(|_| c.bad("identifiant")));
}

/// Énumérations : écrites en nombre, une valeur inconnue se garde.
macro_rules! enums {
    ($($t:ty)*) => {$(
        impl From<$t> for Value {
            fn from(v: $t) -> Self {
                Value::Int(v.value().into())
            }
        }
        impl From<&$t> for Value {
            fn from(v: &$t) -> Self {
                Value::Int(v.value().into())
            }
        }
        impl FromDb for $t {
            fn from_db(cell: Cell<'_>) -> Result<Self, DbError> {
                i32::from_db(cell).map(<$t>::from_value)
            }
        }
    )*};
}

enums!(ItemKind ClockSlotKind StreamServerKind StreamCodec MetadataMode EncoderSignalSource UserRole AlertSeverity);

/// Une ligne lue en valeur seule ou en n-uplet : `ctx.rows::<(i32, String)>(…)`.
pub trait FromRow: Sized {
    fn from_row(row: &DbRow) -> Result<Self, DbError>;
}

impl<T: FromDb> FromRow for T {
    fn from_row(row: &DbRow) -> Result<Self, DbError> {
        row.get(0)
    }
}

macro_rules! tuple_rows {
    ($(($($t:ident $i:tt),+))*) => {$(
        impl<$($t: FromDb),+> FromRow for ($($t,)+) {
            fn from_row(row: &DbRow) -> Result<Self, DbError> {
                Ok(($(row.get::<$t>($i)?,)+))
            }
        }
    )*};
}

tuple_rows! {
    (A 0, B 1)
    (A 0, B 1, C 2)
    (A 0, B 1, C 2, D 3)
    (A 0, B 1, C 2, D 3, E 4)
    (A 0, B 1, C 2, D 3, E 4, F 5)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10)
    (A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11)
}
