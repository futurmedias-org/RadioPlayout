//! Reprise d'une base mAirList (ADR-0032).

mod mair_list_importer;
mod mair_list_mapping;
mod mair_list_model;
mod mair_list_source;
mod screen_slot_converter;
mod slug;

pub use mair_list_importer::MairListImporter;
pub use mair_list_mapping::{
    BUILT_IN_ROOT_RULES, BUILT_IN_SUBFOLDER_RULES, MairListFolderDecision, MairListMapping, MairListNameRule, MairListScreen, NameMap,
    TRASH_MARKERS,
};
pub use mair_list_model::{
    InMemoryMairListSource, MairListImportOptions, MairListImportReport, MairListSnapshot, MairListSource, MlAssignment, MlAttribute,
    MlCampaign, MlCampaignEntry, MlConfig, MlCue, MlFolder, MlFolderConfig, MlItem, MlItemFolder, MlPlayLog, MlRestriction, MlStorage,
    MlSubplaylist, MlTemplate,
};
pub use mair_list_source::MySqlMairListSource;
pub use screen_slot_converter::{ScreenClocks, ScreenSlotConverter, ScreenSlotReport};
#[cfg(feature = "testing")]
pub use screen_slot_converter::{ScreenPosition, SlotKey, find_anchor, screen_positions};
pub use slug::slug;

/// Un XML de mAirList : `None` s'il est illisible, comme s'il etait vide.
fn parse_xml(xml: &str) -> Option<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(xml, options).ok()
}

/// `long.TryParse` d'un attribut : absent ou illisible, `None`.
fn parse_long(text: Option<&str>) -> Option<i64> {
    text?.trim().parse().ok()
}
