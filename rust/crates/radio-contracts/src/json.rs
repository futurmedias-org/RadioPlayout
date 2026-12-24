//! JSON du contrat, tel que l'écrit et le lit le C# (`System.Text.Json`). Pas d'équivalent dans `src/` : ce module tient lieu des options `JsonSerializerDefaults.Web`.
//!
//! Écriture : propriétés en camelCase dans l'ordre du type, `null` écrit (sauf champ marqué `omit_null`), énumérations en nombre, nombres et échappements au format de .NET,
//! propriétés calculées comprises. Lecture : noms sans tenir compte de la casse, dernière valeur gagnante en cas de doublon, nombres acceptés entre guillemets, propriété inconnue
//! ignorée, propriété absente à sa valeur par défaut.
//!
//! Les types du contrat portent aussi `Serialize` et `Deserialize` : `serde_json::to_string` donne un JSON équivalent, mais pas les mêmes octets (`1.0` au lieu de `1`, accents non
//! échappés). Pour écrire comme le C#, passer par [`WEB`] (WebSocket, poste), [`HTTP`] (réponses REST) et les autres options.
//!
//! Écarts assumés, sans effet sur un pair C# : une chaîne ou une liste non facultative reçue `null` ou absente vaut vide, jamais `null` ; une date avec décalage horaire est ramenée en
//! UTC, pas à l'heure locale de la machine ; un nombre hors des limites d'un `double` (`1e999`, que .NET lit comme l'infini et ne sait pas écrire) est refusé ; [`DEFAULT`] lit aussi les noms
//! sans tenir compte de la casse et les nombres entre guillemets, ce que .NET sans option refuse.

use std::cell::Cell;
use std::fmt;
use std::io;
use std::marker::PhantomData;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{NaiveDate, TimeDelta};
use indexmap::IndexMap;
use serde::de::{self, DeserializeOwned, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::{self, Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::ser::{CharEscape, CompactFormatter, Formatter, PrettyFormatter};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::time::DateTime;

// ------------------------------------------------------------------ options

/// Noms des propriétés à l'écriture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Naming {
    /// `cueInMs` : l'API, le WebSocket et les fichiers du poste.
    Camel,
    /// `CueInMs` : les options par défaut de .NET (détails de l'audit).
    Pascal,
}

/// Façon d'écrire : l'équivalent d'un `JsonSerializerOptions`. La lecture accepte la même chose pour toutes, sauf les énumérations en mots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub naming: Naming,
    /// Énumérations écrites par leur nom C# (`JsonStringEnumConverter`) et lues par nom ou par nombre.
    pub named_enums: bool,
    /// Accents, `<`, `&`, `+`… laissés tels quels (`UnsafeRelaxedJsonEscaping`), comme les réponses REST d'ASP.NET Core.
    pub relaxed: bool,
    /// Deux espaces par niveau (`WriteIndented`).
    pub indented: bool,
}

/// `JsonSerializerDefaults.Web` : messages WebSocket, requêtes du poste, journaux en lignes.
pub const WEB: Options = Options {
    naming: Naming::Camel,
    named_enums: false,
    relaxed: false,
    indented: false,
};
/// Réponses REST du serveur.
pub const HTTP: Options = Options { relaxed: true, ..WEB };
/// Fichiers de réglages, sur plusieurs lignes.
pub const FILE: Options = Options { indented: true, ..WEB };
/// Colonnes JSON de la base : énumérations en mots.
pub const STORED: Options = Options { named_enums: true, ..WEB };
/// Options par défaut de .NET : PascalCase.
pub const DEFAULT: Options = Options {
    naming: Naming::Pascal,
    ..WEB
};

thread_local! {
    static NAMING: Cell<Naming> = const { Cell::new(Naming::Camel) };
    static NAMED_ENUMS: Cell<bool> = const { Cell::new(false) };
}

/// Remet les options du fil en place, même après une panique.
struct Scope(Naming, bool);

impl Scope {
    fn enter(o: &Options) -> Self {
        Self(NAMING.replace(o.naming), NAMED_ENUMS.replace(o.named_enums))
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        NAMING.set(self.0);
        NAMED_ENUMS.set(self.1);
    }
}

impl Options {
    /// Erreur si un nombre n'est pas fini : le C# refuse aussi de l'écrire.
    pub fn to_vec<T: Serialize + ?Sized>(&self, value: &T) -> serde_json::Result<Vec<u8>> {
        let _scope = Scope::enter(self);
        let mut out = Vec::with_capacity(256);
        if self.indented {
            value.serialize(&mut serde_json::Serializer::with_formatter(
                &mut out,
                NetFormatter {
                    relaxed: self.relaxed,
                    layout: PrettyFormatter::new(),
                },
            ))?;
        } else {
            value.serialize(&mut serde_json::Serializer::with_formatter(
                &mut out,
                NetFormatter {
                    relaxed: self.relaxed,
                    layout: CompactFormatter,
                },
            ))?;
        }
        Ok(out)
    }

    pub fn to_string<T: Serialize + ?Sized>(&self, value: &T) -> serde_json::Result<String> {
        self.to_vec(value)
            .map(|v| String::from_utf8(v).expect("le JSON écrit est de l'UTF-8"))
    }

    pub fn from_slice<T: DeserializeOwned>(&self, json: &[u8]) -> serde_json::Result<T> {
        let _scope = Scope::enter(self);
        serde_json::from_slice(json)
    }

    pub fn from_str<T: DeserializeOwned>(&self, json: &str) -> serde_json::Result<T> {
        self.from_slice(json.as_bytes())
    }
}

/// [`WEB`]`.to_string`.
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    WEB.to_string(value)
}

/// [`WEB`]`.to_vec`.
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    WEB.to_vec(value)
}

/// [`WEB`]`.from_str`.
pub fn from_str<T: DeserializeOwned>(json: &str) -> serde_json::Result<T> {
    WEB.from_str(json)
}

/// [`WEB`]`.from_slice`.
pub fn from_slice<T: DeserializeOwned>(json: &[u8]) -> serde_json::Result<T> {
    WEB.from_slice(json)
}

// ------------------------------------------------------------------ nombres et échappements de .NET

/// Nombre tel que l'écrit .NET : les chiffres les plus courts, `1` et pas `1.0`, exposant en `1E+20` / `1E-05` au-delà de `max_digits` chiffres ou sous 0,0001.
fn write_number(shortest: &str, max_digits: i32, out: &mut (impl io::Write + ?Sized)) -> io::Result<()> {
    let (mantissa, exponent) = shortest.split_once('e').expect("notation scientifique");
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |m| ("-", m));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exponent: i32 = exponent.parse().expect("exposant");
    if digits == "0" {
        return write!(out, "{sign}0");
    }
    let scale = exponent + 1;
    if scale > max_digits || scale < -3 {
        let (first, rest) = digits.split_at(1);
        let dot = if rest.is_empty() { "" } else { "." };
        return write!(
            out,
            "{sign}{first}{dot}{rest}E{}{:02}",
            if exponent < 0 { '-' } else { '+' },
            exponent.abs()
        );
    }
    if scale <= 0 {
        return write!(out, "{sign}0.{}{digits}", "0".repeat(-scale as usize));
    }
    let scale = scale as usize;
    if digits.len() <= scale {
        write!(out, "{sign}{digits}{}", "0".repeat(scale - digits.len()))
    } else {
        write!(out, "{sign}{}.{}", &digits[..scale], &digits[scale..])
    }
}

struct NetFormatter<L> {
    relaxed: bool,
    layout: L,
}

fn write_escaped<W: ?Sized + io::Write>(writer: &mut W, c: char) -> io::Result<()> {
    for unit in c.encode_utf16(&mut [0; 2]) {
        write!(writer, "\\u{unit:04X}")?;
    }
    Ok(())
}

impl<L: Formatter> NetFormatter<L> {
    fn escapes(&self, c: char) -> bool {
        if c.is_ascii() {
            return c == '\x7f' || (!self.relaxed && matches!(c, '&' | '\'' | '+' | '<' | '>' | '`'));
        }
        if !self.relaxed || u32::from(c) > 0xFFFF {
            return true;
        }
        let code = u32::from(c) as u16;
        let at = crate::escapes::RELAXED.partition_point(|r| r.1 < code);
        crate::escapes::RELAXED.get(at).is_some_and(|r| r.0 <= code)
    }
}

impl<L: Formatter> Formatter for NetFormatter<L> {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        write_number(&format!("{value:e}"), 17, writer)
    }

    fn write_f32<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f32) -> io::Result<()> {
        write_number(&format!("{value:e}"), 9, writer)
    }

    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()> {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            if self.escapes(c) {
                writer.write_all(&fragment.as_bytes()[start..i])?;
                write_escaped(writer, c)?;
                start = i + c.len_utf8();
            }
        }
        writer.write_all(&fragment.as_bytes()[start..])
    }

    fn write_char_escape<W: ?Sized + io::Write>(&mut self, writer: &mut W, escape: CharEscape) -> io::Result<()> {
        writer.write_all(match escape {
            CharEscape::Quote if self.relaxed => b"\\\"",
            CharEscape::Quote => b"\\u0022",
            CharEscape::ReverseSolidus => b"\\\\",
            CharEscape::Solidus => b"/",
            CharEscape::Backspace => b"\\b",
            CharEscape::FormFeed => b"\\f",
            CharEscape::LineFeed => b"\\n",
            CharEscape::CarriageReturn => b"\\r",
            CharEscape::Tab => b"\\t",
            CharEscape::AsciiControl(b) => return write_escaped(writer, char::from(b)),
        })
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.begin_array(writer)
    }
    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.end_array(writer)
    }
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.layout.begin_array_value(writer, first)
    }
    fn end_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.end_array_value(writer)
    }
    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.begin_object(writer)
    }
    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.end_object(writer)
    }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.layout.begin_object_key(writer, first)
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.begin_object_value(writer)
    }
    fn end_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.layout.end_object_value(writer)
    }
}

// ------------------------------------------------------------------ valeurs d'un champ

/// Valeur d'un champ du contrat, écrite et lue selon les règles de `System.Text.Json`.
pub trait Wire: Sized {
    /// Valeur d'une propriété absente (`default(T)` du C# ; vide pour une chaîne, une liste ou un objet).
    fn absent() -> Self;
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error>;
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error>;
    /// Vrai pour un champ facultatif vide : `omit_null` ne l'écrit pas.
    fn is_null(&self) -> bool {
        false
    }
    /// Écriture d'une liste de ces valeurs ; les octets la remplacent par du base64.
    fn write_list<S: Serializer>(list: &[Self], serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(list.len()))?;
        for v in list {
            seq.serialize_element(&Out(v))?;
        }
        seq.end()
    }
    fn read_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Self>, D::Error> {
        deserializer.deserialize_any(ListVisitor(PhantomData))
    }
}

struct ListVisitor<T>(PhantomData<T>);

impl<'de, T: Wire> Visitor<'de> for ListVisitor<T> {
    type Value = Vec<T>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("une liste")
    }
    fn visit_unit<E>(self) -> Result<Vec<T>, E> {
        Ok(Vec::new())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
        let mut list = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(In(v)) = seq.next_element()? {
            list.push(v);
        }
        Ok(list)
    }
}

/// Passerelle d'une valeur de champ vers `serde`.
pub struct Out<'a, T>(pub &'a T);

impl<T: Wire> Serialize for Out<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.write(serializer)
    }
}

/// Passerelle de `serde` vers une valeur de champ.
pub struct In<T>(pub T);

impl<'de, T: Wire> de::Deserialize<'de> for In<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::read(deserializer).map(In)
    }
}

macro_rules! integers {
    ($($t:ident { $($extra:tt)* })*) => {$(
        impl Wire for $t {
            $($extra)*
            fn absent() -> Self {
                0
            }
            fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_i64(i64::from(*self))
            }
            fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = $t;
                    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                        f.write_str("un nombre entier")
                    }
                    fn visit_i64<E: de::Error>(self, v: i64) -> Result<$t, E> {
                        $t::try_from(v).map_err(|_| E::invalid_value(de::Unexpected::Signed(v), &self))
                    }
                    fn visit_u64<E: de::Error>(self, v: u64) -> Result<$t, E> {
                        $t::try_from(v).map_err(|_| E::invalid_value(de::Unexpected::Unsigned(v), &self))
                    }
                    // « -0 » : serde_json le lit comme un nombre à virgule.
                    fn visit_f64<E: de::Error>(self, v: f64) -> Result<$t, E> {
                        if v == 0.0 && v.is_sign_negative() { Ok(0) } else { Err(E::invalid_type(de::Unexpected::Float(v), &self)) }
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<$t, E> {
                        v.parse().map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self))
                    }
                }
                deserializer.deserialize_any(V)
            }
        }
    )*};
}

integers! {
    u8 {
        /// `byte[]` : base64, jamais échappé (`+` compris).
        fn write_list<S: Serializer>(list: &[Self], serializer: S) -> Result<S::Ok, S::Error> {
            RawValue::from_string(format!("\"{}\"", BASE64.encode(list))).map_err(ser::Error::custom)?.serialize(serializer)
        }
        fn read_list<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Self>, D::Error> {
            let text: String = String::read(deserializer)?.chars().filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n')).collect();
            BASE64.decode(text).map_err(|_| de::Error::custom("base64 invalide"))
        }
    }
    i32 {}
    i64 {}
}

macro_rules! floats {
    ($($t:ident $write:ident)*) => {$(
        impl Wire for $t {
            fn absent() -> Self {
                0.0
            }
            fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                if !self.is_finite() {
                    return Err(ser::Error::custom("un nombre infini ou indéfini ne s'écrit pas en JSON"));
                }
                serializer.$write(*self)
            }
            fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl Visitor<'_> for V {
                    type Value = $t;
                    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                        f.write_str("un nombre")
                    }
                    fn visit_i64<E: de::Error>(self, v: i64) -> Result<$t, E> {
                        Ok(v as $t)
                    }
                    fn visit_u64<E: de::Error>(self, v: u64) -> Result<$t, E> {
                        Ok(v as $t)
                    }
                    fn visit_f64<E: de::Error>(self, v: f64) -> Result<$t, E> {
                        Ok(v as $t)
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<$t, E> {
                        match v {
                            "NaN" => Ok($t::NAN),
                            "Infinity" => Ok($t::INFINITY),
                            "-Infinity" => Ok($t::NEG_INFINITY),
                            _ if v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')) => {
                                v.parse().map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self))
                            }
                            _ => Err(E::invalid_value(de::Unexpected::Str(v), &self)),
                        }
                    }
                }
                deserializer.deserialize_any(V)
            }
        }
    )*};
}

floats!(f32 serialize_f32 f64 serialize_f64);

impl Wire for bool {
    fn absent() -> Self {
        false
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(*self)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        de::Deserialize::deserialize(deserializer)
    }
}

impl Wire for String {
    fn absent() -> Self {
        String::new()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        <Option<String> as de::Deserialize>::deserialize(deserializer).map(Option::unwrap_or_default)
    }
}

impl<T: Wire> Wire for Option<T> {
    fn absent() -> Self {
        None
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Some(v) => v.write(serializer),
            None => serializer.serialize_none(),
        }
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Wire> Visitor<'de> for V<T> {
            type Value = Option<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("une valeur ou null")
            }
            fn visit_none<E>(self) -> Result<Option<T>, E> {
                Ok(None)
            }
            fn visit_unit<E>(self) -> Result<Option<T>, E> {
                Ok(None)
            }
            fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<T>, D::Error> {
                T::read(deserializer).map(Some)
            }
        }
        deserializer.deserialize_option(V(PhantomData))
    }
    fn is_null(&self) -> bool {
        self.is_none()
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn absent() -> Self {
        Vec::new()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        T::write_list(self, serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::read_list(deserializer)
    }
}

/// Clé d'un dictionnaire.
pub trait WireKey: Sized + std::hash::Hash + Eq {
    fn write_key(&self) -> String;
    fn read_key(key: &str) -> Option<Self>;
}

impl WireKey for String {
    fn write_key(&self) -> String {
        self.clone()
    }
    fn read_key(key: &str) -> Option<Self> {
        Some(key.to_owned())
    }
}

/// Dictionnaire : les clés gardent leur casse et leur ordre.
impl<K: WireKey, T: Wire> Wire for IndexMap<K, T> {
    fn absent() -> Self {
        IndexMap::new()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (k, v) in self {
            map.serialize_entry(&k.write_key(), &Out(v))?;
        }
        map.end()
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<K, T>(PhantomData<(K, T)>);
        impl<'de, K: WireKey, T: Wire> Visitor<'de> for V<K, T> {
            type Value = IndexMap<K, T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("un objet")
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(IndexMap::new())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = IndexMap::new();
                while let Some((key, In(value))) = map.next_entry::<String, In<T>>()? {
                    let key = K::read_key(&key).ok_or_else(|| de::Error::custom(format!("clé inconnue : « {key} »")))?;
                    out.insert(key, value);
                }
                Ok(out)
            }
        }
        deserializer.deserialize_any(V(PhantomData))
    }
}

fn read_text<'de, D: Deserializer<'de>, T>(deserializer: D, expected: &'static str, parse: fn(&str) -> Option<T>) -> Result<T, D::Error> {
    let text = <String as de::Deserialize>::deserialize(deserializer)?;
    parse(&text).ok_or_else(|| de::Error::invalid_value(de::Unexpected::Str(&text), &expected))
}

impl Wire for DateTime {
    fn absent() -> Self {
        DateTime::MIN
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_text(deserializer, "une date et heure ISO 8601", DateTime::parse)
    }
}

/// `DateOnly` : « 2026-01-31 ».
impl Wire for NaiveDate {
    fn absent() -> Self {
        DateTime::MIN.date()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.format("%Y-%m-%d"))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_text(deserializer, "une date « aaaa-mm-jj »", crate::time::parse_date)
    }
}

/// `TimeSpan` : « 1.02:03:04.5000000 ».
impl Wire for TimeDelta {
    fn absent() -> Self {
        TimeDelta::zero()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&crate::time::format_span(*self))
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_text(deserializer, "une durée « j.hh:mm:ss »", crate::time::parse_span)
    }
}

/// `Guid` : 32 chiffres en minuscules et quatre tirets, aucune autre forme en lecture.
impl Wire for Uuid {
    fn absent() -> Self {
        Uuid::nil()
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        read_text(deserializer, "un identifiant GUID", |t| {
            if t.len() == 36 { Uuid::try_parse(t).ok() } else { None }
        })
    }
}

/// Tuple nommé du C# : ses éléments sont des champs, que `System.Text.Json` n'écrit pas. Il part vide (`{}`) et se relit vide ; voir `ReportSummaryDto`.
macro_rules! tuples {
    ($(($($t:ident),*))*) => {$(
        impl Wire for ($($t,)*) {
            fn absent() -> Self {
                Default::default()
            }
            fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_map(Some(0))?.end()
            }
            fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <IndexMap<String, serde_json::Value> as Wire>::read(deserializer).map(|_| Self::absent())
            }
        }
    )*};
}

tuples!((String, String, i32)(String, i32));

/// Donnée libre (`object`) relue telle quelle.
impl Wire for serde_json::Value {
    fn absent() -> Self {
        serde_json::Value::Null
    }
    fn write<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize(serializer)
    }
    fn read<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        de::Deserialize::deserialize(deserializer)
    }
}

// ------------------------------------------------------------------ types du contrat

/// Nom d'un champ Rust (`cue_in_ms`) en nom C# (`CueInMs`) ou JSON (`cueInMs`), calculé à la compilation.
#[doc(hidden)]
pub const fn field_name(snake: &str, upper_first: bool) -> ([u8; 64], usize) {
    let s = snake.as_bytes();
    let mut out = [0u8; 64];
    // Un champ `r#type` porte le nom `type`.
    let mut i = if s.len() > 2 && s[0] == b'r' && s[1] == b'#' { 2 } else { 0 };
    let mut n = 0;
    let mut upper = upper_first;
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

#[doc(hidden)]
pub const fn field_str(name: &'static ([u8; 64], usize)) -> &'static str {
    match std::str::from_utf8(name.0.split_at(name.1).0) {
        Ok(s) => s,
        Err(_) => panic!("nom de champ non ASCII"),
    }
}

#[doc(hidden)]
pub fn pick_name(camel: &'static str, pascal: &'static str) -> &'static str {
    match NAMING.get() {
        Naming::Camel => camel,
        Naming::Pascal => pascal,
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __field_name {
    ($f:ident) => {
        $crate::json::pick_name(
            const { $crate::json::field_str(&const { $crate::json::field_name(stringify!($f), false) }) },
            const { $crate::json::field_str(&const { $crate::json::field_name(stringify!($f), true) }) },
        )
    };
}

/// Rang d'une propriété lue parmi les champs d'un type, sans tenir compte de la casse.
#[doc(hidden)]
pub struct FieldIndex(pub &'static [&'static str]);

impl<'de> DeserializeSeed<'de> for FieldIndex {
    type Value = Option<usize>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Option<usize>, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for FieldIndex {
    type Value = Option<usize>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("un nom de propriété")
    }
    fn visit_str<E>(self, key: &str) -> Result<Option<usize>, E> {
        Ok(self
            .0
            .iter()
            .position(|n| *n == key)
            .or_else(|| self.0.iter().position(|n| n.eq_ignore_ascii_case(key))))
    }
}

#[doc(hidden)]
pub fn next_value<'de, T: Wire, A: MapAccess<'de>>(map: &mut A) -> Result<T, A::Error> {
    map.next_value::<In<T>>().map(|v| v.0)
}

#[doc(hidden)]
pub fn skip_value<'de, A: MapAccess<'de>>(map: &mut A) -> Result<(), A::Error> {
    map.next_value::<IgnoredAny>().map(drop)
}

#[doc(hidden)]
pub fn write_field<S: ser::SerializeStruct, T: Wire>(s: &mut S, name: &'static str, value: &T, omit_null: bool) -> Result<(), S::Error> {
    if omit_null && value.is_null() {
        s.skip_field(name)
    } else {
        s.serialize_field(name, &Out(value))
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __default_value {
    ($t:ty) => {
        <$t as $crate::json::Wire>::absent()
    };
    ($t:ty, $d:expr) => {
        $d
    };
}

/// Un `record` du contrat : la structure, sa valeur par défaut (celle d'un objet JSON vide), son écriture et sa lecture.
///
/// ```
/// radio_contracts::record! {
///     /// Exemple.
///     pub struct ExampleDto {
///         pub name: String,
///         pub take: i32 = 200,
///         pub remember: Option<bool>; omit_null,
///     }
///     computed { is_big: bool }
/// }
/// impl ExampleDto {
///     pub fn is_big(&self) -> bool {
///         self.take > 100
///     }
/// }
/// let e: ExampleDto = radio_contracts::json::from_str(r#"{"NAME":"é"}"#).unwrap();
/// assert_eq!(radio_contracts::json::HTTP.to_string(&e).unwrap(), r#"{"name":"é","take":200,"isBig":true}"#);
/// ```
#[macro_export]
macro_rules! record {
    (
        $(#[$meta:meta])*
        pub struct $name:ident $(<$g:ident = $gd:ty>)? {
            $( $(#[$fm:meta])* pub $f:ident : $t:ty $(= $d:expr)? $(; $omit:ident)? ),* $(,)?
        }
        $( computed { $( $c:ident : $ct:ty ),* $(,)? } )?
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name $(<$g = $gd>)? {
            $( $(#[$fm])* pub $f: $t, )*
        }

        impl $(<$g: $crate::json::Wire>)? Default for $name $(<$g>)? {
            fn default() -> Self {
                Self { $( $f: $crate::__default_value!($t $(, $d)?), )* }
            }
        }

        impl $(<$g: $crate::json::Wire>)? $crate::__private::serde::Serialize for $name $(<$g>)? {
            fn serialize<S: $crate::__private::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                const FIELDS: usize = [$( stringify!($f), )* $($( stringify!($c), )*)?].len();
                let mut s = serializer.serialize_struct(stringify!($name), FIELDS)?;
                $( $crate::json::write_field(&mut s, $crate::__field_name!($f), &self.$f, false $(|| stringify!($omit) == "omit_null")?)?; )*
                $($( $crate::json::write_field::<_, $ct>(&mut s, $crate::__field_name!($c), &self.$c(), false)?; )*)?
                $crate::__private::serde::ser::SerializeStruct::end(s)
            }
        }

        impl<'de $(, $g: $crate::json::Wire)?> $crate::__private::serde::Deserialize<'de> for $name $(<$g>)? {
            fn deserialize<D: $crate::__private::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V<T>(std::marker::PhantomData<T>);
                impl<'de $(, $g: $crate::json::Wire)?> $crate::__private::serde::de::Visitor<'de> for V<$name $(<$g>)?> {
                    type Value = $name $(<$g>)?;
                    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                        f.write_str(concat!("un objet ", stringify!($name)))
                    }
                    #[allow(unused_assignments, unused_mut)]
                    fn visit_map<A: $crate::__private::serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                        const NAMES: &[&str] = &[$( const { $crate::json::field_str(&const { $crate::json::field_name(stringify!($f), false) }) }, )*];
                        let mut out = <$name $(<$g>)? as Default>::default();
                        while let Some(index) = map.next_key_seed($crate::json::FieldIndex(NAMES))? {
                            let Some(index) = index else {
                                $crate::json::skip_value(&mut map)?;
                                continue;
                            };
                            let mut at = 0usize;
                            $(
                                if index == at {
                                    out.$f = $crate::json::next_value(&mut map)?;
                                    continue;
                                }
                                at += 1;
                            )*
                        }
                        Ok(out)
                    }
                }
                deserializer.deserialize_map(V(std::marker::PhantomData))
            }
        }

        impl $(<$g: $crate::json::Wire>)? $crate::json::Wire for $name $(<$g>)? {
            fn absent() -> Self {
                Self::default()
            }
            fn write<S: $crate::__private::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $crate::__private::serde::Serialize::serialize(self, serializer)
            }
            /// `null` vaut un objet vide.
            fn read<'de, D: $crate::__private::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                <Option<Self> as $crate::__private::serde::Deserialize>::deserialize(deserializer).map(Option::unwrap_or_default)
            }
        }
    };
}

/// Lecture d'une énumération : un nombre ; un nom aussi, seulement avec [`Options::named_enums`].
#[doc(hidden)]
pub fn read_enum<'de, D: Deserializer<'de>, T>(
    deserializer: D,
    from_value: fn(i32) -> T,
    from_name: fn(&str) -> Option<T>,
) -> Result<T, D::Error> {
    struct V<T>(fn(i32) -> T, fn(&str) -> Option<T>);
    impl<T> Visitor<'_> for V<T> {
        type Value = T;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("la valeur d'une énumération")
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<T, E> {
            i32::try_from(v)
                .map(self.0)
                .map_err(|_| E::invalid_value(de::Unexpected::Signed(v), &self))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<T, E> {
            i32::try_from(v)
                .map(self.0)
                .map_err(|_| E::invalid_value(de::Unexpected::Unsigned(v), &self))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<T, E> {
            if NAMED_ENUMS.get() { (self.1)(v) } else { None }.ok_or_else(|| E::invalid_value(de::Unexpected::Str(v), &self))
        }
    }
    deserializer.deserialize_any(V(from_value, from_name))
}

#[doc(hidden)]
pub fn write_enum<S: Serializer>(serializer: S, value: i32, name: Option<&'static str>) -> Result<S::Ok, S::Error> {
    match name {
        Some(name) if NAMED_ENUMS.get() => serializer.serialize_str(name),
        _ => serializer.serialize_i32(value),
    }
}

/// Une énumération du contrat. Elle voyage en nombre ; une valeur que cette version ne connaît pas se lit, se garde et se réécrit telle quelle (`Unknown`), comme en C#. L'égalité et
/// l'ordre suivent le nombre, `Display` et les clés de dictionnaire donnent le nom C#.
#[macro_export]
macro_rules! wire_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident { $( $(#[$vm:meta])* $v:ident = $n:literal ),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy)]
        pub enum $name {
            $( $(#[$vm])* $v, )*
            /// Valeur inconnue de cette version du contrat.
            Unknown(i32),
        }

        impl $name {
            /// Toutes les valeurs connues.
            pub const ALL: &[$name] = &[$( $name::$v, )*];

            pub const fn value(self) -> i32 {
                match self {
                    $( $name::$v => $n, )*
                    $name::Unknown(v) => v,
                }
            }

            pub const fn from_value(value: i32) -> Self {
                match value {
                    $( $n => $name::$v, )*
                    v => $name::Unknown(v),
                }
            }

            /// Nom C# ; `None` pour une valeur inconnue.
            pub const fn name(self) -> Option<&'static str> {
                match self {
                    $( $name::$v => Some(stringify!($v)), )*
                    $name::Unknown(_) => None,
                }
            }

            /// Valeur d'un nom C# (casse indifférente) ou d'un nombre écrit.
            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.name().is_some_and(|n| n.eq_ignore_ascii_case(text))).or_else(|| text.parse().ok().map(Self::from_value))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::from_value(0)
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.value() == other.value()
            }
        }

        impl Eq for $name {}

        impl PartialOrd for $name {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(other))
            }
        }

        impl Ord for $name {
            fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                self.value().cmp(&other.value())
            }
        }

        impl std::hash::Hash for $name {
            fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
                self.value().hash(state);
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self.name() {
                    Some(name) => f.pad(name),
                    None => std::fmt::Display::fmt(&self.value(), f),
                }
            }
        }

        impl $crate::__private::serde::Serialize for $name {
            fn serialize<S: $crate::__private::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $crate::json::write_enum(serializer, self.value(), self.name())
            }
        }

        impl<'de> $crate::__private::serde::Deserialize<'de> for $name {
            fn deserialize<D: $crate::__private::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                $crate::json::read_enum(deserializer, Self::from_value, Self::parse)
            }
        }

        impl $crate::json::Wire for $name {
            fn absent() -> Self {
                Self::default()
            }
            fn write<S: $crate::__private::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $crate::__private::serde::Serialize::serialize(self, serializer)
            }
            fn read<'de, D: $crate::__private::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                $crate::__private::serde::Deserialize::deserialize(deserializer)
            }
        }

        impl $crate::json::WireKey for $name {
            fn write_key(&self) -> String {
                self.to_string()
            }
            fn read_key(key: &str) -> Option<Self> {
                Self::parse(key)
            }
        }
    };
}
