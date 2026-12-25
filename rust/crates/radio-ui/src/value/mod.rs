//! Valeurs des proprietes et leur lecture depuis un texte XAML.

mod color;
mod color_names;
pub mod enums;
mod geometry;
mod transition;
mod units;

use std::{collections::HashMap, rc::Rc};

pub use color::{BoxShadow, Brush, Color};
pub use geometry::Geometry;
pub(crate) use geometry::{empty as empty_path, skia_rect};
pub use transition::{Easing, Transition};
pub use units::{
    CornerRadius, GridDefinition, GridLength, GridUnit, Matrix, Point, Rect, RelativePoint, Size, Thickness, number, separated,
};

use crate::{
    model::Data,
    registry::TypeId,
    style::{ControlTheme, Template},
    tree::ElementId,
    xaml::XamlObject,
};
use enums::EnumInfo;

/// Texte qui ne peut pas devenir la valeur attendue.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind} illisible : « {text} »")]
pub struct ParseError {
    kind: String,
    text: String,
}

impl ParseError {
    pub fn new(kind: impl Into<String>, text: &str) -> Self {
        Self {
            kind: kind.into(),
            text: text.to_owned(),
        }
    }
}

/// Valeur d'une propriete. Le partage par `Rc` suffit : l'arbre appartient a un seul fil.
#[derive(Default, Debug, Clone)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Double(f64),
    /// Texte, y compris un nom de famille de polices.
    Text(Rc<str>),
    /// Valeur d'enumeration, avec les nombres d'Avalonia.
    Enum(i32),
    Thickness(Thickness),
    CornerRadius(CornerRadius),
    Color(Color),
    Brush(Brush),
    BoxShadows(Rc<[BoxShadow]>),
    Geometry(Geometry),
    GridLength(GridLength),
    GridDefinitions(Rc<[GridDefinition]>),
    Point(Point),
    RelativePoint(RelativePoint),
    Rect(Rect),
    Transform(Matrix),
    /// Duree, en secondes.
    Time(f64),
    Type(TypeId),
    Element(ElementId),
    /// Elements d'un `ItemsControl`, ou morceaux d'un texte.
    List(Rc<[Value]>),
    Template(Rc<Template>),
    Theme(Rc<ControlTheme>),
    Transitions(Rc<[Transition]>),
    /// Objet decrit dans un fichier mais pas construit a cet etage : menu, geste, format de nombre.
    Object(Rc<XamlObject>),
    /// Pics d'une onde.
    Bytes(Rc<[u8]>),
    /// Donnee du programme, que les liaisons lisent par le nom de ses membres : une ligne de liste, un choix.
    Record(Rc<HashMap<Rc<str>, Value>>),
    /// ViewModel, ligne d'une liste ou action.
    Data(Data),
    /// Methode d'un controle qu'une vue emploie comme une commande : `$parent[TextBox].Copy`.
    Method(ElementId, Method),
}

/// Methodes des controles que les vues nomment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    LineUp,
    LineDown,
    Cut,
    Copy,
    Paste,
    Clear,
    SelectAll,
    Undo,
    Redo,
}

impl Value {
    pub fn text(text: &str) -> Self {
        Self::Text(text.into())
    }

    pub fn record<'a>(members: impl IntoIterator<Item = (&'a str, Value)>) -> Self {
        Self::Record(Rc::new(members.into_iter().map(|(name, value)| (name.into(), value)).collect()))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_double(&self) -> Option<f64> {
        match self {
            Self::Double(v) | Self::Time(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Double(v) => Some(*v as i64),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_brush(&self) -> Option<Brush> {
        match self {
            Self::Brush(brush) => Some(brush.clone()),
            Self::Color(color) => Some(Brush::new(*color)),
            _ => None,
        }
    }

    pub fn as_element(&self) -> Option<ElementId> {
        match self {
            Self::Element(id) => Some(*id),
            _ => None,
        }
    }

    pub fn as_data(&self) -> Option<&Data> {
        match self {
            Self::Data(data) => Some(data),
            _ => None,
        }
    }

    /// Texte affiche pour cette valeur, comme `ToString()` sous la culture francaise.
    pub fn display(&self) -> String {
        match self {
            Self::Text(text) => text.to_string(),
            Self::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            Self::Int(v) => v.to_string(),
            Self::Double(v) => v.to_string().replace('.', ","),
            Self::Data(data) => data.display(),
            _ => String::new(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Double(_) | Self::Int(_), Self::Double(_) | Self::Int(_)) => {
                let (a, b) = (self.as_double(), other.as_double());
                a == b || a.zip(b).is_some_and(|(a, b)| a.is_nan() && b.is_nan())
            }
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Enum(a), Self::Enum(b)) => a == b,
            (Self::Thickness(a), Self::Thickness(b)) => a == b,
            (Self::CornerRadius(a), Self::CornerRadius(b)) => a == b,
            (Self::Color(a), Self::Color(b)) => a == b,
            (Self::Brush(a), Self::Brush(b)) => a == b,
            (Self::BoxShadows(a), Self::BoxShadows(b)) => a == b,
            (Self::Geometry(a), Self::Geometry(b)) => a == b,
            (Self::GridLength(a), Self::GridLength(b)) => a == b,
            (Self::GridDefinitions(a), Self::GridDefinitions(b)) => a == b,
            (Self::Point(a), Self::Point(b)) => a == b,
            (Self::RelativePoint(a), Self::RelativePoint(b)) => a == b,
            (Self::Rect(a), Self::Rect(b)) => a == b,
            (Self::Transform(a), Self::Transform(b)) => a == b,
            (Self::Time(a), Self::Time(b)) => a == b,
            (Self::Type(a), Self::Type(b)) => a == b,
            (Self::Element(a), Self::Element(b)) => a == b,
            (Self::List(a), Self::List(b)) => Rc::ptr_eq(a, b) || a == b,
            (Self::Data(a), Self::Data(b)) => a == b,
            (Self::Template(a), Self::Template(b)) => Rc::ptr_eq(a, b),
            (Self::Theme(a), Self::Theme(b)) => Rc::ptr_eq(a, b),
            (Self::Transitions(a), Self::Transitions(b)) => Rc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Rc::ptr_eq(a, b),
            (Self::Bytes(a), Self::Bytes(b)) => Rc::ptr_eq(a, b),
            (Self::Record(a), Self::Record(b)) => Rc::ptr_eq(a, b),
            (Self::Method(a, x), Self::Method(b, y)) => a == b && x == y,
            _ => false,
        }
    }
}

/// Ce qu'une propriete accepte.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Bool,
    Int,
    Double,
    Text,
    Enum(Rc<EnumTable>),
    Thickness,
    CornerRadius,
    Color,
    Brush,
    BoxShadows,
    Geometry,
    GridLength,
    GridDefinitions,
    Point,
    RelativePoint,
    Transform,
    Time,
    Element,
    Elements,
    Template,
    Theme,
    /// N'importe quelle valeur ; un texte y reste un texte.
    Any,
}

/// Noms et valeurs d'une enumeration du catalogue.
#[derive(Debug, PartialEq, Eq)]
pub struct EnumTable {
    pub name: String,
    pub values: Vec<(String, i32)>,
}

impl EnumTable {
    /// Valeur d'un nom, d'une liste de noms (`Alt,Shift`) ou d'un nombre.
    fn parse(&self, text: &str) -> Option<i32> {
        text.split(',').map(str::trim).try_fold(0, |all, name| {
            self.values
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| *v)
                .or_else(|| name.parse().ok())
                .map(|v| all | v)
        })
    }
}

impl From<&EnumInfo> for EnumTable {
    fn from(info: &EnumInfo) -> Self {
        Self {
            name: info.name.to_owned(),
            values: info.values.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect(),
        }
    }
}

impl Kind {
    /// Lit un texte XAML.
    pub fn parse(&self, text: &str) -> Result<Value, ParseError> {
        Ok(match self {
            Self::Bool => match text.trim() {
                t if t.eq_ignore_ascii_case("true") => Value::Bool(true),
                t if t.eq_ignore_ascii_case("false") => Value::Bool(false),
                _ => return Err(ParseError::new("booléen", text)),
            },
            Self::Int => Value::Int(text.trim().parse().map_err(|_| ParseError::new("entier", text))?),
            Self::Double => Value::Double(number(text)?),
            Self::Enum(table) => Value::Enum(table.parse(text).ok_or_else(|| ParseError::new(table.name.as_str(), text))?),
            Self::Thickness => Value::Thickness(Thickness::parse(text)?),
            Self::CornerRadius => Value::CornerRadius(CornerRadius::parse(text)?),
            Self::Color => Value::Color(Color::parse(text)?),
            Self::Brush => Value::Brush(Brush::new(Color::parse(text)?)),
            Self::BoxShadows => Value::BoxShadows(BoxShadow::parse_list(text)?.into()),
            Self::Geometry => Value::Geometry(Geometry::parse(text)?),
            Self::GridLength => Value::GridLength(GridLength::parse(text)?),
            Self::GridDefinitions => Value::GridDefinitions(GridDefinition::parse_list(text)?.into()),
            Self::Point => match RelativePoint::parse(text)? {
                RelativePoint { point, relative: false } => Value::Point(point),
                _ => return Err(ParseError::new("point", text)),
            },
            Self::RelativePoint => Value::RelativePoint(RelativePoint::parse(text)?),
            Self::Transform => Value::Transform(Matrix::parse(text)?),
            Self::Time => Value::Time(parse_time(text)?),
            Self::Text | Self::Any | Self::Element | Self::Elements | Self::Template | Self::Theme => Value::text(text),
        })
    }

    /// Adapte une ressource ou le resultat d'une liaison : couleur vers pinceau, texte vers nombre, entier vers reel.
    pub fn convert(&self, value: Value) -> Option<Value> {
        match (self, value) {
            (_, Value::Null) => Some(Value::Null),
            (Self::Any, value) => Some(value),
            (Self::Text, value @ Value::Text(_)) => Some(value),
            (Self::Text, value) => Some(Value::text(&value.display())),
            (kind, Value::Text(text)) => kind.parse(&text).ok(),
            (Self::Brush, Value::Color(color)) => Some(Value::Brush(Brush::new(color))),
            (Self::Double, Value::Int(v)) => Some(Value::Double(v as f64)),
            (Self::Int, Value::Double(v)) => Some(Value::Int(v as i64)),
            (Self::GridLength, Value::Double(v)) => Some(Value::GridLength(GridLength {
                value: v,
                unit: GridUnit::Pixel,
            })),
            (Self::Thickness, Value::Double(v)) => Some(Value::Thickness(Thickness::uniform(v))),
            (Self::CornerRadius, Value::Double(v)) => Some(Value::CornerRadius(CornerRadius::uniform(v))),
            (kind, value) => kind.accepts(&value).then_some(value),
        }
    }

    fn accepts(&self, value: &Value) -> bool {
        matches!(
            (self, value),
            (Self::Bool, Value::Bool(_))
                | (Self::Int, Value::Int(_))
                | (Self::Double, Value::Double(_))
                | (Self::Enum(_), Value::Enum(_))
                | (Self::Thickness, Value::Thickness(_))
                | (Self::CornerRadius, Value::CornerRadius(_))
                | (Self::Color, Value::Color(_))
                | (Self::Brush, Value::Brush(_))
                | (Self::BoxShadows, Value::BoxShadows(_))
                | (Self::Geometry, Value::Geometry(_))
                | (Self::GridLength, Value::GridLength(_))
                | (Self::GridDefinitions, Value::GridDefinitions(_))
                | (Self::Point, Value::Point(_))
                | (Self::RelativePoint, Value::RelativePoint(_))
                | (Self::Transform, Value::Transform(_))
                | (Self::Time, Value::Time(_))
                | (Self::Element, Value::Element(_))
                | (Self::Elements, Value::List(_))
                | (Self::Template, Value::Template(_))
                | (Self::Theme, Value::Theme(_))
                | (_, Value::Object(_))
        )
    }
}

/// Duree en secondes : `0:0:0.15`, `00:00:01`, ou un nombre de jours comme `TimeSpan.Parse`.
fn parse_time(text: &str) -> Result<f64, ParseError> {
    let error = || ParseError::new("durée", text);
    let parts: Vec<f64> = text
        .trim()
        .split(':')
        .map(|p| p.parse())
        .collect::<Result<_, _>>()
        .map_err(|_| error())?;
    match parts[..] {
        [days] => Ok(days * 86400.0),
        [hours, minutes] => Ok(hours * 3600.0 + minutes * 60.0),
        [hours, minutes, seconds] => Ok(hours * 3600.0 + minutes * 60.0 + seconds),
        _ => Err(error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_become_typed_values() {
        assert_eq!(Kind::Double.parse("Auto").unwrap(), Value::Double(f64::NAN));
        assert_eq!(Kind::Time.parse("0:0:0.15").unwrap(), Value::Time(0.15));
        assert_eq!(
            Kind::Thickness.parse("8,4").unwrap(),
            Value::Thickness(Thickness::new(8.0, 4.0, 8.0, 4.0))
        );
        let table = Kind::Enum(Rc::new((&enums::Dock::INFO).into()));
        assert_eq!(table.parse("right").unwrap(), Value::Enum(2));
        assert_eq!(table.parse("milieu").unwrap_err().to_string(), "Dock illisible : « milieu »");
        assert!(Kind::Thickness.parse("1,2,3").is_err());
        assert!(Kind::Bool.parse("oui").is_err());
    }

    #[test]
    fn resources_are_adapted_to_the_property() {
        let brush = Kind::Brush.convert(Value::Color(Color::from_argb(0xff11_2233))).unwrap();
        assert_eq!(brush.as_brush().unwrap().color(), Color::from_argb(0xff11_2233));
        assert_eq!(Kind::Double.convert(Value::Int(3)).unwrap(), Value::Double(3.0));
        assert!(Kind::Thickness.convert(Value::Bool(true)).is_none());
    }

    #[test]
    fn grids_and_transforms_are_read() {
        let columns = GridDefinition::parse_list("Auto,*, 2.5*,120").unwrap();
        assert_eq!(columns.len(), 4);
        assert_eq!(
            columns[2].length,
            GridLength {
                value: 2.5,
                unit: GridUnit::Star
            }
        );
        assert!(GridDefinition::parse_list("deux").is_err());
        let turn = Matrix::parse("rotate(-90deg)").unwrap();
        let p = turn.apply(Point::new(1.0, 0.0));
        assert!((p.x).abs() < 1e-9 && (p.y + 1.0).abs() < 1e-9);
        assert!(Matrix::parse("tourne(3)").is_err());
        assert!(Matrix::parse("rotate(").is_err());
    }
}
