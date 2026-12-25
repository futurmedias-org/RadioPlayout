use std::{ops::Deref, rc::Rc};

use radio_contracts::StationSummaryDto;
use radio_ui::{
    model::{Bindable, ObservableList, ToValue},
    value::Value,
};

/// Une station du compte dans une liste. Les vues la choisissent par le nom du contrat (`DataType="contracts:StationSummaryDto"`).
#[derive(Debug, Clone, PartialEq)]
pub struct StationItem(StationSummaryDto);

/// Les stations du compte, dans l'ordre de ce poste : l'ecran de connexion et la barre de titre partagent la meme liste.
pub type Stations = Rc<ObservableList<Rc<StationItem>>>;

impl StationItem {
    pub fn new(station: StationSummaryDto) -> Rc<Self> {
        Rc::new(Self(station))
    }

    pub fn dto(&self) -> &StationSummaryDto {
        &self.0
    }
}

impl Deref for StationItem {
    type Target = StationSummaryDto;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Bindable for StationItem {
    fn type_name(&self) -> &'static str {
        "StationSummaryDto"
    }

    fn member(&self, name: &str) -> Option<Value> {
        Some(match name {
            "Id" => self.id.to_value(),
            "Code" => self.code.to_value(),
            "Name" => self.name.to_value(),
            "TimeZone" => self.time_zone.to_value(),
            "IsEnabled" => self.is_enabled.to_value(),
            "MediaCount" => self.media_count.to_value(),
            "Hosted" => self.hosted.to_value(),
            "State" => self.state.to_value(),
            "StateReason" => self.state_reason.to_value(),
            "StreamUrl" => self.stream_url.to_value(),
            _ => return None,
        })
    }

    fn equals(&self, other: &dyn Bindable) -> bool {
        (other as &dyn std::any::Any).downcast_ref::<Self>() == Some(self)
    }
}
