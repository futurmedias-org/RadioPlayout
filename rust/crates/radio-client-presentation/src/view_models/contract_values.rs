//! Valeurs du contrat telles que les vues les lisent et les ecrivent.

use std::{fmt, ops::Deref, rc::Rc};

use chrono::NaiveDate;
use radio_contracts::{CategoryDto, ItemKind};
use radio_ui::{
    model::{Bindable, FromValue, ToValue},
    value::Value,
};

use crate::services::category_order;

/// Nature d'un element dans une liste de choix (`DataType="contracts:ItemKind"`) : son nom C#.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindValue(pub ItemKind);

impl ToValue for KindValue {
    fn to_value(&self) -> Value {
        Value::text(&self.0.to_string())
    }
}

impl FromValue for KindValue {
    fn from_value(value: &Value) -> Option<Self> {
        ItemKind::parse(value.as_text()?).map(Self)
    }
}

/// Jour d'un champ de date, sans heure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DayValue(pub NaiveDate);

impl ToValue for DayValue {
    fn to_value(&self) -> Value {
        Value::text(&self.0.format("%Y-%m-%d").to_string())
    }
}

impl FromValue for DayValue {
    fn from_value(value: &Value) -> Option<Self> {
        NaiveDate::parse_from_str(value.as_text()?.get(..10)?, "%Y-%m-%d").ok().map(Self)
    }
}

/// Une categorie dans une liste de choix (`contracts:CategoryDto`). `Path` est son chemin (« Bruitages › Foule ») : un nom seul se lit mal dans une longue
/// liste, deux familles ont souvent une categorie du meme nom.
#[derive(Clone, PartialEq)]
pub struct CategoryItem {
    dto: CategoryDto,
    path: String,
}

impl CategoryItem {
    /// `all` : la liste ou elle se choisit, qui porte ses parents.
    pub fn new(dto: CategoryDto, all: &[CategoryDto]) -> Rc<Self> {
        let path = category_order::path(&dto, all);
        Rc::new(Self { dto, path })
    }

    /// Toute une liste, dans son ordre.
    pub fn list(all: &[CategoryDto]) -> Vec<Rc<Self>> {
        all.iter().map(|category| Self::new(category.clone(), all)).collect()
    }

    pub fn dto(&self) -> &CategoryDto {
        &self.dto
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

impl Deref for CategoryItem {
    type Target = CategoryDto;

    fn deref(&self) -> &Self::Target {
        &self.dto
    }
}

impl fmt::Debug for CategoryItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CategoryItem({} {})", self.dto.id, self.path)
    }
}

impl Bindable for CategoryItem {
    fn type_name(&self) -> &'static str {
        "CategoryDto"
    }

    fn member(&self, name: &str) -> Option<Value> {
        Some(match name {
            "Id" => self.id.to_value(),
            "Code" => self.code.to_value(),
            "Name" => self.name.to_value(),
            "Kind" => KindValue(self.kind).to_value(),
            "Color" => self.color.to_value(),
            "ParentId" => self.parent_id.to_value(),
            "Path" => self.path.to_value(),
            _ => return None,
        })
    }

    fn equals(&self, other: &dyn Bindable) -> bool {
        (other as &dyn std::any::Any).downcast_ref::<Self>() == Some(self)
    }

    /// Sans gabarit, la liste ecrit deja le chemin.
    fn display(&self) -> String {
        self.path.clone()
    }
}
